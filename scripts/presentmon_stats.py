"""Summarize or compare PresentMon captures as JSON. No game or recorder required."""

from __future__ import annotations

import argparse
import csv
import json
import math
from pathlib import Path
from statistics import median


def summarize(intervals):
    """Use the inverse of the nearest-rank p99 and p99.9 for frame-rate lows."""
    intervals.sort()
    count = len(intervals)
    total = math.fsum(intervals)
    hitches = sum(ms >= 100 for ms in intervals)

    def percentile(p):
        return intervals[math.ceil(count * p / 1000) - 1]

    return {
        "count": count,
        "seconds": round(total / 1000, 4),
        "average_fps": round(1000 * count / total, 2),
        "low_1pct_fps": round(1000 / percentile(990), 2) if count >= 100 else None,
        "low_0_1pct_fps": round(1000 / percentile(999), 2) if count >= 1000 else None,
        "mean_ms": round(total / count, 4),
        "median_ms": round(median(intervals), 4),
        "p95_ms": percentile(950),
        "p99_ms": percentile(990),
        "p99_9_ms": percentile(999),
        "max_ms": intervals[-1],
        "ge100_ms": hitches,
        "ge100_ms_per_minute": round(hitches * 60000 / total, 4),
    }


def analyze(stream):
    rows = csv.reader(stream, strict=True)
    header = next(rows, [])
    if len(header) != len(set(header)):
        raise ValueError("duplicate column name")
    required = ("Application", "ProcessID", "SwapChainAddress", "DisplayedTime")
    for field in required:
        if field not in header:
            raise ValueError(f"missing {field} column")
    identity = [header.index(name) for name in required[:3]]
    columns = {name: header.index(name) for name in
               ("DisplayedTime", "FrameTime", "MsBetweenPresents") if name in header}
    intervals = {name: [] for name in columns}
    stream_id = None
    count = 0
    for row in rows:
        if len(row) != len(header):
            raise ValueError(f"wrong column count on line {rows.line_num}")
        key = tuple(row[i].strip() for i in identity)
        if not all(key):
            raise ValueError(f"missing stream identity on line {rows.line_num}")
        if stream_id is None:
            stream_id = key
        elif stream_id != key:
            raise ValueError("capture must contain one application, process and swap chain")
        count += 1
        for name, index in columns.items():
            raw = row[index].strip()
            if raw in ("NA", ""):
                continue
            try:
                ms = float(raw)
            except ValueError:
                raise ValueError(f"invalid {name} on line {rows.line_num}") from None
            if not math.isfinite(ms) or ms < 0:
                raise ValueError(f"invalid {name} on line {rows.line_num}")
            if ms > 0:
                intervals[name].append(ms)
    if not intervals["DisplayedTime"]:
        raise ValueError("no positive DisplayedTime intervals")
    return {
        "rows": count,
        "intervals": {name: summarize(values) for name, values in intervals.items() if values},
    }


def read_capture(path):
    with path.open(encoding="utf-8-sig", newline="") as stream:
        return analyze(stream)


def compare(baseline, candidate):
    """Only compare matching metrics. Keep both sample sizes for context."""
    delta = {}
    for name, current in candidate["intervals"].items():
        if name not in baseline["intervals"]:
            continue
        old = baseline["intervals"][name]
        delta[name] = {
            key: round(value - old[key], 4) if value is not None and old[key] is not None else None
            for key, value in current.items()
            if key not in ("count", "seconds", "ge100_ms")
        }
    return {"baseline": baseline, "candidate": candidate, "candidate_minus_baseline": delta}


def main(argv=None):
    parser = argparse.ArgumentParser(prog="presentmon_stats.py", description=__doc__,
                                     allow_abbrev=False, exit_on_error=False)
    parser.add_argument("capture", type=Path, help="PresentMon CSV with display tracking")
    parser.add_argument("--baseline", type=Path, help="compare against another run of the same scene")
    # argparse and OSError can echo private paths in diagnostics shared in bug reports.
    try:
        args, extra = parser.parse_known_args(argv)
    except argparse.ArgumentError:
        parser.error("invalid arguments, see --help")
    if extra:
        parser.error("unexpected arguments, quote paths containing spaces")
    which = "capture"
    try:
        result = read_capture(args.capture)
        if args.baseline is not None:
            which = "baseline"
            result = compare(read_capture(args.baseline), result)
        report = json.dumps(result, allow_nan=False, indent=2)
    except OSError:
        parser.error(f"cannot read {which}, check the path and file permissions")
    except UnicodeError:
        parser.error(f"{which} must be a UTF-8 CSV")
    except (ValueError, OverflowError, csv.Error) as error:
        parser.error(f"{which}: {error}")
    print(report)


if __name__ == "__main__":
    main()
