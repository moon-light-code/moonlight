"""Session diagnostics for VODKA. Python 3.10+, standard library only."""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import time
import uuid


def save(path, data):
    temp = path.with_suffix(".tmp")
    temp.write_text(json.dumps(data, indent=2), encoding="utf-8")
    temp.replace(path)


def windows_events(start, end):
    if os.name != "nt":
        return None
    command = """
$ErrorActionPreference='Stop'
$from=[datetimeoffset]::FromUnixTimeSeconds(%d).LocalDateTime
$to=[datetimeoffset]::FromUnixTimeSeconds(%d).LocalDateTime
$events=foreach($log in 'System','Application'){
    try {
        Get-WinEvent -FilterHashtable @{LogName=$log;StartTime=$from;EndTime=$to;Id=153,4101,1000,1001} |
          Where-Object { $_.ProviderName -in 'Display','nvlddmkm','amdwddmg' -or $_.Message -match 'vodka.exe' } |
          Select-Object ProviderName,Id,RecordId,@{n='utc';e={$_.TimeCreated.ToUniversalTime().ToString('o')}}
    } catch { if ($_.FullyQualifiedErrorId -notlike 'NoMatchingEventsFound*') {throw} }
}
ConvertTo-Json -InputObject @($events) -Compress
""" % (start, end + 1)
    try:
        import ctypes
        directory = ctypes.create_unicode_buffer(32768)
        length = ctypes.windll.kernel32.GetSystemDirectoryW(directory, len(directory))
        if not 0 < length < len(directory):
            return None
        shell = Path(directory.value) / "WindowsPowerShell/v1.0/powershell.exe"
        raw = subprocess.check_output([str(shell), "-NoProfile", "-Command", command],
                                      timeout=20, stderr=subprocess.DEVNULL)
        return [row for row in json.loads(raw) or [] if isinstance(row, dict)]
    except (OSError, subprocess.SubprocessError, ValueError):
        return None


def autosave(title):
    try:
        latest = max((title / "saves").glob("*/*/SARC0015~*/v*/manifest"),
                     key=lambda path: path.stat().st_mtime_ns)
        return {"version": latest.parent.name, "modified": latest.stat().st_mtime,
                "bytes": (latest.parent / "0").stat().st_size}
    except (ValueError, OSError):
        return None


def last_crash(path):
    try:
        lines = path.read_text(encoding="utf-8", errors="replace").splitlines()
    except OSError:
        return None
    for i in reversed(range(len(lines))):
        match = re.match(r"unix time (\d+), process (\d+)", lines[i])
        if match:
            stamp, pid = map(int, match.groups())
            report = "\n".join(lines[i+1:]).strip()
            stop = re.search(r"a list stopped at command (\d+) of (\d+) \(([^)]*)\)", report)
            shader = re.search(r"command \d+ \(op 6 Dispatch\): dispatch \[compute (\w+)\]", report)
            history = re.findall(r"; flight history session=([^;\n]+)", report)
            return dict(timestamp=stamp, pid=pid, complete=bool(report), flight_history=history,
                        reason=re.findall(r"0x887A[0-9A-Fa-f]{4}", report),
                        stopped=stop.groups() if stop else None,
                        compute=shader[1] if shader else None,
                        page_fault_absent="no page fault recorded" in report)
    return None


def append_new(source, offset, target):
    try:
        stream = source.open("rb")
    except OSError:
        return offset
    with stream:
        if os.fstat(stream.fileno()).st_size >= offset:
            stream.seek(offset)
        remaining = os.fstat(stream.fileno()).st_size - stream.tell()
        if remaining <= 0:
            return stream.tell()
        with target.open("ab") as output:
            while remaining and (chunk := stream.read(min(remaining, 65536))):
                output.write(chunk)
                remaining -= len(chunk)
        return stream.tell()


def watch(root, title, folder, command, flights):
    folder.mkdir(parents=True)
    captures = folder / "captures"
    captures.mkdir()
    if flights:
        (folder / "flight-history").touch()
    sources = {"launcher.log": root / "logs/launcher.log", "crashes.log": title / "crashes.log"}
    offsets = {key: path.stat().st_size if path.exists() else 0 for key, path in sources.items()}
    state = dict(session=folder.name, start=time.time(), sources=list(sources), watcher=os.getpid(),
                 capture_dir=str(captures), status="watching")
    save(folder / "index.json", state)
    print(json.dumps(state), flush=True)
    child = None
    try:
        if command:
            env = dict(os.environ, LARP_CAPTURE=str(captures), VODKA_DEBUG_SESSION=str(folder))
            if flights:
                env["LARP_D3D12_DRED"] = "1"
            with (folder / "runtime.log").open("ab") as log:
                child = subprocess.Popen(command, cwd=root, env=env, stdout=log, stderr=log)
        while True:
            finished = child is not None and child.poll() is not None
            for key, path in sources.items():
                previous = offsets[key]
                offsets[key] = append_new(path, previous, folder / key)
                if previous != offsets[key]:
                    event = dict(session=folder.name, source=key, offset=offsets[key], time=time.time())
                    if key == "crashes.log":
                        event["crash"] = last_crash(folder / key)
                        event["autosave"] = autosave(title)
                    print(json.dumps(event), flush=True)
            if finished:
                break
            time.sleep(.5)
    except KeyboardInterrupt:
        state["interrupted"] = True
        if child is not None and child.poll() is None:
            try:
                child.wait(timeout=3)
            except subprocess.TimeoutExpired:
                child.terminate()
                try:
                    child.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    child.kill()
                    child.wait()
        for key, path in sources.items():
            append_new(path, offsets[key], folder / key)
    finally:
        state.update(end=time.time(), status="closed", autosave=autosave(title),
                     crash=last_crash(folder / "crashes.log"))
        events = windows_events(state["start"], state["end"])
        if events is not None:
            save(folder / "windows.json", events)
        state["artifacts"] = [str(p.relative_to(folder)) for p in folder.rglob("*") if p.is_file()]
        state["missing"] = [key for key in (*sources, "windows.json") if not (folder / key).exists()]
        save(folder / "index.json", state)
        print(json.dumps(state), flush=True)
    if state.get("interrupted"):
        return 130
    return child.returncode if child and child.returncode is not None else 0


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=Path.cwd())
    parser.add_argument("--title", default="7952987A", help="Eight hexadecimal title ID digits")
    parser.add_argument("--data", type=Path, help="Override launcher data directory")
    parser.add_argument("--session", type=Path)
    parser.add_argument("--flights", action="store_true", help="Request DRED and runtime flight history")
    parser.add_argument("action", choices=["watch", "capture", "status", "last-crash"])
    parser.add_argument("command", nargs=argparse.REMAINDER)
    args = parser.parse_args()
    root = args.root.resolve()
    if not re.fullmatch("[0-9a-fA-F]{8}", args.title):
        parser.error("invalid title ID")
    title = (args.data or root / "data").resolve() / args.title.upper()
    folder = args.session.resolve() if args.session else None
    if args.action == "watch":
        folder = folder or root / "logs/sessions" / uuid.uuid4().hex
        command = args.command
        if command and command[0] == "--":
            command = command[1:]
        return watch(root, title, folder, command, args.flights)
    if args.action == "last-crash":
        result = last_crash((folder or title) / "crashes.log")
        print(json.dumps(result))
        return 0 if result else 1
    if not folder:
        parser.error("--session required")
    state = json.loads((folder / "index.json").read_bytes())
    if not isinstance(state, dict) or state.get("status") not in ("watching", "closed"):
        parser.error("invalid session status")
    if args.action == "capture":
        if state["status"] != "watching":
            parser.error("session closed")
        (folder / "captures/now").touch(exist_ok=False)
        print(json.dumps({"session": folder.name, "requested": True}))
    else:
        state["capture_pending"] = (folder / "captures/now").exists()
        state["files"] = {str(path.relative_to(folder)): path.stat().st_size
                          for path in folder.rglob("*") if path.is_file()}
        print(json.dumps(state))
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError) as error:
        sys.exit(str(error))
