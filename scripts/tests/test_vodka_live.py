import json
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import unittest

CLI = Path(__file__).resolve().parents[1] / "vodka_live.py"


class LiveTest(unittest.TestCase):
    def test_receipts(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            (root / "captures").mkdir()
            command = [sys.executable, str(CLI), "--session", temp, "--timeout", "10"]
            with subprocess.Popen(command + ["shell"], stdin=subprocess.PIPE,
                                  stdout=subprocess.PIPE, text=True) as child:
                for action in ("ping", "capture"):
                    child.stdin.write(action + "\n")
                    child.stdin.flush()
                    request = root / "live/request"
                    for _ in range(100):
                        if request.exists():
                            break
                        time.sleep(.01)
                    token, received = request.read_text().split()
                    self.assertEqual(received, action)
                    request.unlink()
                    (root / "live" / (token + ".ack")).write_text("42")
                    if action == "capture":
                        image = root / "captures/frame-42.png"
                        image.write_bytes(b"\x89PNG\r\n\x1a\n")
                        other = subprocess.run(command + ["ping"], capture_output=True, timeout=5)
                        self.assertEqual(json.loads(other.stdout)["status"], "busy")
                        with image.open("ab") as stream:
                            stream.write(b"\0\0\0\0IEND\xaeB\x60\x82")
                    result = json.loads(child.stdout.readline())
                    self.assertEqual(result["status"], "ok")
                    self.assertEqual(result["request"], token)
                child.communicate("quit\n", timeout=5)
                self.assertEqual(child.returncode, 0)

    def test_absent_runtime(self):
        with tempfile.TemporaryDirectory() as temp:
            result = subprocess.run([sys.executable, str(CLI), "--session", temp,
                                     "--timeout", ".1", "ping"], capture_output=True)
            self.assertEqual(result.returncode, 1)
            self.assertEqual(json.loads(result.stdout)["status"], "ack_timeout")
            self.assertFalse(Path(temp, "live/request").exists())


if __name__ == "__main__":
    unittest.main()
