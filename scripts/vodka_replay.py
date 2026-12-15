"""Capture a local RenderDoc target on demand or replay its D3D12 frame offline."""
import argparse
from collections import Counter
import json
from pathlib import Path
import shutil
import sys
import time
import uuid


def capture(rd, session, ident, pid, timeout, source_dir):
    control = rd.CreateTargetControl("", ident, "VODKA diagnostics", False)
    if not control:
        raise RuntimeError("Cannot open the local RenderDoc target")
    try:
        if not control.Connected() or control.GetPID() != pid:
            raise RuntimeError("Check the target ID, PID and whether another client is connected")
        deadline = time.monotonic() + timeout
        # Drain existing capture notifications before requesting a new frame.
        while time.monotonic() < deadline:
            message = control.ReceiveMessage()
            if message.type == rd.TargetControlMessageType.Noop:
                break
            if message.type == rd.TargetControlMessageType.Disconnected:
                raise RuntimeError("Target disconnected before request")
        else:
            raise TimeoutError("Target did not become ready")
        started = int(time.time())
        control.TriggerCapture(1)
        while time.monotonic() < deadline:
            message = control.ReceiveMessage()
            if message.type == rd.TargetControlMessageType.Disconnected:
                raise RuntimeError("Target disconnected before capture")
            if message.type != rd.TargetControlMessageType.NewCapture:
                continue
            frame = message.newCapture
            if frame.timestamp < started:
                continue
            source = Path(frame.path)
            if not source.is_absolute() or source.drive.lower() != source_dir.drive.lower():
                raise RuntimeError("Capture outside the selected directory")
            # Windows may report an 8.3 alias for the configured directory.
            if source.parent.resolve(strict=True) != source_dir:
                raise RuntimeError("Capture outside the selected directory")
            source = source.resolve(strict=True)
            if source.parent != source_dir or source.suffix.lower() != ".rdc" or not source.is_file():
                raise RuntimeError("Expected a local RDC capture")
            if type(frame.frameNumber) is not int or frame.frameNumber < 0:
                raise RuntimeError("Invalid frame number")
            target = session / f"frame-{frame.frameNumber}-{uuid.uuid4().hex}.rdc"
            partial = target.with_suffix(".partial")
            try:
                shutil.copyfile(source, partial)
                partial.replace(target)
            finally:
                partial.unlink(missing_ok=True)
            return dict(session=session.name, frame=frame.frameNumber, file=target.name)
        raise TimeoutError("No fresh frame received before the deadline")
    finally:
        control.Shutdown()


def flatten(actions):
    for action in actions:
        yield action
        yield from flatten(action.children)


def replay(rd, path, loops):
    handle = rd.OpenCaptureFile()
    try:
        result = handle.OpenFile(str(path), "", None)
        if result != rd.ResultCode.Succeeded:
            raise RuntimeError(str(result))
        if handle.DriverName() != "D3D12":
            raise ValueError("Expected D3D12")
        result, controller = handle.OpenCapture(rd.ReplayOptions(), None)
        if result != rd.ResultCode.Succeeded:
            raise RuntimeError(str(result))
        try:
            counts = Counter()
            last = 0
            for action in flatten(controller.GetRootActions()):
                last = max(last, action.eventId)
                for kind in ("Drawcall", "Dispatch", "Copy", "Clear"):
                    if action.flags & getattr(rd.ActionFlags, kind):
                        counts[kind] += 1
            if not last:
                raise ValueError("Frame has no replayable events")
            timings = []
            for _ in range(loops):
                controller.SetFrameEvent(0, True)
                start = time.perf_counter()
                controller.SetFrameEvent(last, True)
                timings.append((time.perf_counter() - start) * 1000)
            return dict(session=path.parent.name, file=path.name, actions=dict(counts),
                        last_event=last, host_replay_ms=timings)
        finally:
            controller.Shutdown()
    finally:
        handle.Shutdown()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--session", type=Path, required=True)
    actions = parser.add_subparsers(dest="action", required=True)
    record = actions.add_parser("capture")
    record.add_argument("--ident", type=int, required=True)
    record.add_argument("--pid", type=int, required=True)
    record.add_argument("--source-dir", type=Path, required=True)
    record.add_argument("--timeout", type=int, default=60)
    play = actions.add_parser("replay")
    play.add_argument("file", type=Path)
    play.add_argument("--loops", type=int, default=1)
    args = parser.parse_args()
    session = args.session.resolve(strict=True)
    if args.action == "replay":
        path = (session / args.file).resolve(strict=True)
        if path.parent != session or path.suffix.lower() != ".rdc" or not 1 <= args.loops <= 100:
            parser.error("Use a session RDC and 1..100 loops")
    else:
        source_dir = args.source_dir.resolve(strict=True)
        if not source_dir.is_dir() or not 1 <= args.timeout <= 300:
            parser.error("Use a local capture directory and timeout of 1..300 seconds")
    if not sys.flags.isolated:
        parser.error("Run with python -I in a trusted RenderDoc environment")
    import renderdoc as rd
    rd.InitialiseReplay(rd.GlobalEnvironment(), [])
    try:
        if args.action == "capture":
            report = capture(rd, session, args.ident, args.pid, args.timeout, source_dir)
        else:
            report = replay(rd, path, args.loops)
        output = session / f"replay-{uuid.uuid4().hex}.json"
        output.write_text(json.dumps(report), encoding="utf-8")
        print(json.dumps(report))
    finally:
        rd.ShutdownReplay()


if __name__ == "__main__":
    main()
