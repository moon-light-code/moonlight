"""Keep recent VODKA frame timing, stalls and removal events as JSON."""
import argparse
from collections import deque
import json
from pathlib import Path
import re
import time

CLOCK = re.compile(rb"(\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d+Z)")
TIMING = re.compile(rb"(\d{1,10}(?:\.\d+)?) fps, (\d{1,10}(?:\.\d+)?) ms/frame")
WAIT = re.compile(rb"card wait ended .*?ms=(\d+)")
STALL = re.compile(rb"Wait on gpu fence timed out after (\d+)ms value (\d+)")


def parse(line):
    stamp = CLOCK.search(line)
    if not stamp:
        return None
    event = {"utc": stamp[1].decode()}
    if match := TIMING.search(line):
        event.update(kind="timing", fps=float(match[1]), ms=float(match[2]))
    elif match := STALL.search(line):
        event.update(kind="timeout", ms=int(match[1]), fence=int(match[2]))
    elif match := WAIT.search(line):
        event.update(kind="wait", ms=int(match[1]))
    elif b"host GPU device removed" in line:
        event.update(kind="removed")
    else:
        return None
    return event


def collect(folder, limit, follow):
    history = deque(maxlen=limit)
    output = folder / "metrics.json"
    source = None
    offset = 0
    total = 0
    while True:
        index = folder / "index.json"
        try:
            state = json.loads(index.read_bytes())
            closed = isinstance(state, dict) and state.get("status") == "closed"
        except (OSError, ValueError):
            closed = False
        if source is None:
            for name in ("launcher.log", "runtime.log"):
                candidate = folder / name
                if candidate.exists() and candidate.stat().st_size:
                    source = candidate
                    break
        before = total
        if source:
            with source.open("rb") as log:
                if source.stat().st_size < offset:
                    offset = total = 0
                    before = -1
                    history.clear()
                log.seek(offset)
                for line in log:
                    if not line.endswith(b"\n") and follow and not closed:
                        break
                    offset += len(line)
                    event = parse(line)
                    if event:
                        total += 1
                        history.append(event)
        if total != before or closed or not follow:
            snapshot = dict(session=folder.name, total=total, evicted=total-len(history),
                            events=list(history), source=source.name if source else None)
            temp = output.with_suffix(".tmp")
            temp.write_text(json.dumps(snapshot), encoding="utf-8")
            temp.replace(output)
            print(json.dumps(snapshot), flush=True)
        if closed or not follow:
            return snapshot
        time.sleep(.5)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--session", type=Path, required=True)
    parser.add_argument("--limit", type=int, default=256)
    parser.add_argument("--follow", action="store_true")
    options = parser.parse_args()
    if not 1 <= options.limit <= 4096:
        parser.error("limit must be 1..4096")
    collect(options.session.resolve(), options.limit, options.follow)
