"""Build local HTML and JSON reports from VODKA session artifacts."""
import argparse
from datetime import datetime, timezone
from html import escape
import json
import re
import math
import tempfile
from pathlib import Path
from urllib.parse import quote


def utc(value):
    return datetime.fromtimestamp(value, timezone.utc).isoformat(timespec="milliseconds")


def atomic_write(path, content):
    stream = tempfile.NamedTemporaryFile(dir=path.parent, delete=False)
    temp = Path(stream.name)
    try:
        with stream:
            stream.write(content.encode("utf-8"))
        temp.replace(path)
    finally:
        temp.unlink(missing_ok=True)


def normalize(value):
    if not isinstance(value, str):
        raise ValueError("invalid timestamp")
    # Python 3.10 accepts three or six fractional digits.
    stamp = re.sub(r"(?<=\d\d:\d\d:\d\d)\.(\d+)",
                   lambda m: "." + m[1][:6].ljust(6, "0"), value.replace("Z", "+00:00"))
    parsed = datetime.fromisoformat(stamp)
    if parsed.tzinfo is None:
        raise ValueError("missing UTC offset")
    return parsed.astimezone(timezone.utc).isoformat(timespec="microseconds")


def watchdog(root, crash):
    path = root / "crashes.log"
    if not crash or not path.is_file():
        return None
    header = f"unix time {crash['timestamp']}, process {crash['pid']}"
    active = False
    with path.open(encoding="utf-8", errors="replace") as stream:
        for line in stream:
            if line.startswith("unix time "):
                active = line.strip() == header
            elif active:
                match = re.search(r"card wait for (.*?) exceeded LARP_CARD_WAIT_BOUND_S after (\d+) s, "
                                  r"submissions started (\d+), finished (\d+)", line)
                if match:
                    return dict(wait=match[1], seconds=int(match[2]), started=int(match[3]),
                                finished=int(match[4]))
    return None


def collect(root):
    unavailable = []

    def read(name, default):
        try:
            value = json.loads((root / name).read_bytes())
            if isinstance(value, type(default)):
                return value
        except (OSError, ValueError):
            pass
        unavailable.append(name)
        return default

    index = read("index.json", {})
    metrics = read("metrics.json", {})
    windows = read("windows.json", [])
    events = []
    rows = metrics.get("events", [])
    if not isinstance(rows, list):
        unavailable.append("metrics.json")
        rows = []
    for name, entries in (("metrics.json", rows), ("windows.json", windows)):
        for row in entries:
            try:
                stamp = normalize(row["utc"])
                if name == "windows.json":
                    row = dict(kind="windows", provider=row["ProviderName"],
                               event_id=row["Id"], record=row["RecordId"])
                if not isinstance(row["kind"], str) or not row["kind"]:
                    raise ValueError
                if row["kind"] == "timing":
                    for key in ("fps", "ms"):
                        if type(row[key]) not in (int, float) or not math.isfinite(row[key]):
                            raise ValueError
                events.append(dict(row, utc=stamp))
            except (KeyError, TypeError, ValueError, OverflowError):
                unavailable.append(name)

    def indexed(kind, field, detail):
        record = index.get(kind)
        if record is None:
            return {}
        try:
            stamp = normalize(utc(record[field]))
            events.append(dict(utc=stamp, kind=kind, **{detail: record[detail]}))
            return record
        except (KeyError, TypeError, ValueError, OverflowError, OSError):
            unavailable.append("index.json")
            return {}

    crash = indexed("crash", "timestamp", "pid")
    save = indexed("autosave", "modified", "version")
    missing = index.get("missing", [])
    if not isinstance(missing, list) or not all(isinstance(x, str) for x in missing):
        unavailable.append("index.json")
        missing = []
    events.sort(key=lambda event: event["utc"])
    findings = []
    stall = watchdog(root, crash)
    if stall:
        crash["watchdog"] = stall
        findings.append(f"GPU watchdog expired after {stall['seconds']} s waiting for {stall['wait']}. "
                        f"Submissions outstanding: {stall['started'] - stall['finished']}.")
    if isinstance(crash.get("reason"), list) and "0x887A0006" in crash["reason"]:
        findings.append("Device hung. Check the stopped command and queue context.")
    if any(row["kind"] == "timeout" for row in events):
        findings.append("GPU fence timeout recorded. Compare its time with the first driver event.")
    if crash and not crash.get("complete"):
        findings.append("Incomplete crash record.")
    if save and crash and save["modified"] > crash["timestamp"]:
        findings.append("The current autosave postdates the crash.")
    if not crash:
        findings.append("No crash record in the session index.")
    captures = [p.relative_to(root).as_posix() for p in sorted((root / "captures").glob("*.png"))
                if p.is_file() and p.resolve().is_relative_to(root)]
    extras = {p.name: read(p.name, {}) for p in sorted(root.glob("replay-*.json"))}
    if (root / "comparison.json").exists():
        extras["comparison.json"] = read("comparison.json", {})
    return dict(session=str(index.get("session", root.name)), timeline=events, triage=findings,
                unavailable=sorted(set(unavailable + missing)),
                evicted=metrics.get("evicted", 0), captures=captures, crash=crash,
                artifacts=index.get("artifacts", []), experiments=extras)


def render(report):
    def block(data):
        return "<pre>" + escape(json.dumps(data, indent=2, ensure_ascii=False)) + "</pre>"

    page = ["""<!doctype html><html lang="en"><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>VODKA session</title><style>
body{max-width:74rem;margin:auto;padding:2rem;background:#101923;color:#eaf3fc;font:16px system-ui}
h2,a{color:#7cdeb8}pre{white-space:pre-wrap;overflow-wrap:anywhere}
section{background:#192735;padding:1rem;border-radius:.6rem;margin:1rem 0}
img{max-width:19rem;width:100%}table{width:100%;text-align:left}td{border-bottom:1px solid #395065;padding:.5rem}
svg{width:100%;height:130px}td:last-child{overflow-wrap:anywhere}
</style><body>""", "<h1>VODKA · " + escape(report["session"]) + "</h1>",
            '<a href="report.json">Session JSON</a><section><h2>Triage</h2>']
    page.extend("<p>" + escape(message) + "</p>" for message in report["triage"])
    page.append(block({key: report[key] for key in ("unavailable", "evicted", "crash")}))
    page.append("</section>")
    for key, label in [("fps", "Frames per second"), ("ms", "Frame time (ms)")]:
        samples = [float(e[key]) for e in report["timeline"] if e["kind"] == "timing"]
        if not samples:
            continue
        peak = max(max(samples), 1)
        points = " ".join(f"{i*990/max(1,len(samples)-1):.2f},{120-v*110/peak:.2f}"
                          for i, v in enumerate(samples))
        page.append(f'<section><h2>{label}</h2>Range {min(samples):.1f} – {max(samples):.1f} · '
                    f'{len(samples)} samples<svg viewBox="-5 0 1000 130" preserveAspectRatio="none">'
                    f'<polyline fill="none" stroke="#7cdeb8" stroke-width="2" points="{points}"/></svg></section>')
    if report["captures"]:
        page.append("<h2>Captures</h2>")
        for name in report["captures"]:
            url = quote(name)
            page.append(f'<a href="{url}"><img loading="lazy" src="{url}" alt="{escape(name)}"></a>')
    page.append("<h2>Timeline (UTC)</h2><table><tr><th>Time</th><th>Event</th><th>Details</th></tr>")
    for row in report["timeline"]:
        detail = {k: v for k, v in row.items() if k not in ("utc", "kind")}
        page.append(f'<tr><td>{escape(row["utc"])}</td><td>{escape(row["kind"])}</td>'
                    f'<td>{escape(json.dumps(detail))}</td></tr>')
    page.append("</table><h2>Experiments</h2>" + block(report["experiments"]))
    page.append("<h2>Artifacts</h2>" + block(report["artifacts"]) + "</body></html>")
    return "\n".join(page)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--session", required=True, type=Path)
    root = parser.parse_args().session.resolve(strict=True)
    report = collect(root)
    atomic_write(root / "report.json", json.dumps(report, indent=2))
    atomic_write(root / "report.html", render(report))
    print(json.dumps({"session": report["session"], "report": str(root / "report.html")}))
