#!/usr/bin/env python3
"""Summarise gameplay frame rates from one or more VODKA play logs.

Reads the five-second `larp_gpu::host: <fps> fps, <ms> ms/frame (...), <n> draws/frame`
lines, skips menu/loading intervals (fewer than --min-draws draws a frame) and prints
median and low-percentile fps plus fps per draw-count band, so two runs of the same
route can be compared:

    python3 linux/fps-summary.py base/Vodka_play.log tuned/Vodka_play.log
"""

import argparse
import re
import statistics
import sys

LINE = re.compile(r"larp_gpu::host: ([0-9.]+) fps, ([0-9.]+) ms/frame \(([0-9.]+) ms preparing.*?\), (\d+) draws/frame")
ANSI = re.compile(r"\x1b\[[0-9;]*m")
BANDS = [(0, 3000), (3000, 5000), (5000, 7000), (7000, 10**9)]


def pct(values, p):
    values = sorted(values)
    return values[min(len(values) - 1, int(p / 100 * len(values)))]


def summarise(path, min_draws):
    rows = []
    with open(path, errors="replace") as f:
        for line in f:
            m = LINE.search(ANSI.sub("", line))
            if m and int(m.group(4)) >= min_draws:
                rows.append((float(m.group(1)), float(m.group(3)), int(m.group(4))))
    print(f"== {path}")
    if not rows:
        print(f"   no gameplay intervals (>= {min_draws} draws/frame)")
        return
    fps = [r[0] for r in rows]
    prep = [r[1] for r in rows]
    print(
        f"   intervals {len(rows)}  fps median {statistics.median(fps):.1f}  "
        f"p10 {pct(fps, 10):.1f}  min {min(fps):.1f}  preparing median {statistics.median(prep):.2f} ms"
    )
    # Frame time against draws: compares runs whose scenes spent different time at each load.
    xs = [r[2] / 1000 for r in rows]
    ys = [1000 / r[0] for r in rows]
    if len(rows) >= 10 and len(set(xs)) > 1:
        mx, my = statistics.mean(xs), statistics.mean(ys)
        slope = sum((x - mx) * (y - my) for x, y in zip(xs, ys)) / sum((x - mx) ** 2 for x in xs)
        base = my - slope * mx
        at = "  ".join(f"{k}k: {1000 / (base + k * slope):.1f} fps" for k in (4, 6, 8))
        print(f"   fit: {base:.2f} ms + {slope:.2f} ms per 1k draws  ->  {at}")
    for lo, hi in BANDS:
        band = [r[0] for r in rows if lo <= r[2] < hi]
        if band:
            label = f"{lo}+" if hi == 10**9 else f"{lo}-{hi}"
            print(f"   draws {label:>9}: fps median {statistics.median(band):5.1f}  (n={len(band)})")


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("logs", nargs="+")
    ap.add_argument("--min-draws", type=int, default=1000, help="skip intervals below this (menus, loading)")
    args = ap.parse_args()
    for path in args.logs:
        summarise(path, args.min_draws)
    return 0


if __name__ == "__main__":
    sys.exit(main())
