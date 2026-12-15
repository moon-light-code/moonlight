"""Run one controller script against two VODKA builds and compare timed samples."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import statistics
import subprocess
import sys
import time

SAMPLE = re.compile(rb"(\d+(?:\.\d+)?) fps, (\d+(?:\.\d+)?) ms/frame")


def measure(folder, skip):
    values = []
    with (folder / "runtime.log").open("rb") as log:
        for line in log:
            if match := SAMPLE.search(line):
                values.append(float(match[2]))
    values = values[skip:]
    return {"samples": len(values), "median_ms": statistics.median(values) if values else None}


def digest(path):
    sha = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            sha.update(block)
    return sha.hexdigest()


def run_case(folder, command, script, seed, skip, timeout=600):
    folder.mkdir()
    data = folder / "data"
    if seed:
        shutil.copytree(seed, data)
    else:
        data.mkdir()
    captures = folder / "captures"
    captures.mkdir()
    env = dict(os.environ, LARP_INPUT_SCRIPT=str(script), LARP_DATA_DIR=str(data),
               LARP_CAPTURE=str(captures), VODKA_DEBUG_SESSION=str(folder),
               LARP_CACHE_DIR=str(folder / "cache"))
    start = time.time()
    with (folder / "runtime.log").open("wb") as log:
        try:
            code = subprocess.run(command, cwd=folder, env=env, timeout=timeout,
                                  stdout=log, stderr=subprocess.STDOUT).returncode
        except subprocess.TimeoutExpired:
            code = None
    state = dict(session=folder.name, status="closed", start=start, end=time.time(),
                 exit_code=code, timed_out=code is None, **measure(folder, skip))
    (folder / "index.json").write_text(json.dumps(state), encoding="utf-8")
    return state


def compare(a, b):
    if any(case["exit_code"] != 0 or case["median_ms"] is None or not case["samples"] for case in (a, b)):
        return {"status": "inconclusive"}
    return {"status": "measured", "delta_median_ms": b["median_ms"] - a["median_ms"]}


def summarize(cases):
    values = [case["median_ms"] for case in cases]
    valid = all(case["exit_code"] == 0 and case["samples"] for case in cases)
    return dict(runs=cases, samples=sum(case["samples"] for case in cases),
                exit_code=next((c["exit_code"] for c in cases if c["exit_code"] != 0), 0),
                median_ms=statistics.median(values) if valid else None,
                stdev_ms=statistics.stdev(values) if valid and len(values) > 1 else None)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--a", type=Path, required=True)
    parser.add_argument("--b", type=Path, required=True)
    parser.add_argument("--script", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--seed", type=Path, help="Copy this test data directory into each run")
    parser.add_argument("--timeout", type=int, default=600, help="Seconds per run (1..86400)")
    parser.add_argument("--repeat", type=int, default=1, help="Pairs to run (1..20)")
    parser.add_argument("--skip", type=int, default=1, help="Warmup samples to ignore")
    parser.add_argument("game", type=Path)
    parser.add_argument("options", nargs=argparse.REMAINDER)
    args = parser.parse_args()
    if not 1 <= args.timeout <= 86400 or not 1 <= args.repeat <= 20:
        parser.error("timeout must be 1..86400 and repeat must be 1..20")
    root = args.output.resolve()
    if args.skip < 0 or (args.seed and root.is_relative_to(args.seed.resolve())):
        parser.error("use a nonnegative skip and output outside the seed")
    root.mkdir(parents=True)
    script = root / "input.txt"
    shutil.copyfile(args.script, script)
    report = {"input_sha256": digest(script)}
    builds = {"A": args.a.resolve(), "B": args.b.resolve()}
    cases = {"A": [], "B": []}
    for i in range(args.repeat):
        for key in ("AB" if i % 2 == 0 else "BA"):
            command = [str(builds[key]), "run", str(args.game.resolve()), "--execute", *args.options]
            folder = root / (key if not i else f"{key}-{i+1}")
            cases[key].append(run_case(folder, command, script, args.seed, args.skip, args.timeout))
    for key, build in builds.items():
        report[key] = dict(summarize(cases[key]), build_sha256=digest(build))
    report.update(compare(report["A"], report["B"]))
    (root / "comparison.json").write_text(json.dumps(report, indent=2), encoding="utf-8")
    print(json.dumps(report))
    return 0 if report["status"] == "measured" else 2


if __name__ == "__main__":
    sys.exit(main())
