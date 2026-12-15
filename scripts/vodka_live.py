"""Send ping or capture to a running VODKA diagnostics session."""
import argparse
import json
import os
from pathlib import Path
import sys
import time
import uuid


def complete_png(path):
    try:
        with path.open("rb") as image:
            if image.read(8) != b"\x89PNG\r\n\x1a\n":
                return False
            image.seek(-12, os.SEEK_END)
            return image.read() == b"\0\0\0\0IEND\xaeB\x60\x82"
    except OSError:
        return False


def send(root, action, timeout):
    directory = root / "live"
    directory.mkdir(exist_ok=True)
    token = uuid.uuid4().hex
    result = dict(session=root.name, request=token, action=action)
    request = directory / "request"
    receipt = directory / (token + ".ack")
    temp = directory / token
    deadline = time.monotonic() + timeout
    # Serialize clients until the image has arrived. A second trigger can
    # otherwise move the runtime's pending capture to a different present.
    # The OS releases this lock even when a client is killed.
    lock = (directory / "busy").open("a+b")
    try:
        if os.name == "nt":
            import msvcrt
            lock.seek(0)
            msvcrt.locking(lock.fileno(), msvcrt.LK_NBLCK, 1)
        else:
            import fcntl
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except OSError:
        lock.close()
        return dict(result, status="busy")
    try:
        temp.write_bytes(f"{token} {action}".encode("ascii"))
        os.replace(temp, request)
        while time.monotonic() < deadline:
            if receipt.exists():
                frame = int(receipt.read_bytes())
                result["frame"] = frame
                if action == "ping":
                    return dict(result, status="ok")
                image = root / "captures" / f"frame-{frame}.png"
                if complete_png(image):
                    return dict(result, status="ok", image=str(image))
            time.sleep(.05)
        return dict(result, status="image_timeout" if "frame" in result else "ack_timeout")
    finally:
        try:
            for path in (temp, request):
                path.unlink(missing_ok=True)
        finally:
            lock.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--session", type=Path, required=True)
    parser.add_argument("--timeout", type=float, default=10)
    parser.add_argument("action", choices=["ping", "capture", "shell"])
    args = parser.parse_args()
    if not 0 < args.timeout <= 300:
        parser.error("timeout must be in (0, 300]")
    interactive = args.action == "shell"
    if interactive:
        print("Enter ping, capture or quit", file=sys.stderr)
    for line in sys.stdin if interactive else [args.action]:
        action = line.strip()
        if action == "quit":
            break
        if action not in ("ping", "capture"):
            print(json.dumps({"status": "invalid_command"}), flush=True)
            continue
        result = send(args.session.resolve(), action, args.timeout)
        print(json.dumps(result), flush=True)
        if not interactive:
            return 0 if result["status"] == "ok" else 1
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError) as error:
        sys.exit(str(error))
