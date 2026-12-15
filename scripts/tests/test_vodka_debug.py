import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

CLI = Path(__file__).resolve().parents[1] / "vodka_debug.py"


class SessionTest(unittest.TestCase):
    def test_invalid_index(self):
        with tempfile.TemporaryDirectory() as temp:
            for data in ("{}", "[]", "{"):
                Path(temp, "index.json").write_text(data)
                for action in ("status", "capture"):
                    result = subprocess.run([sys.executable, str(CLI), "--session", temp, action],
                                            capture_output=True)
                    self.assertNotEqual(result.returncode, 0)
                    self.assertNotIn(b"Traceback", result.stderr)

    def test_live(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            folder = root / "test-run"
            args = [sys.executable, str(CLI), "--root", temp, "--session", str(folder)]
            title = root / "data/7952987A"
            title.mkdir(parents=True)
            (title / "crashes.log").write_text("unix time 1, process 1\nold\n")
            fake = """
import os, time
from pathlib import Path
trigger = Path(os.environ['LARP_CAPTURE']) / 'now'
for _ in range(200):
    if trigger.exists():
        trigger.unlink()
        break
    time.sleep(.05)
else:
    raise RuntimeError('no capture')
with Path('data/7952987A/crashes.log').open('a') as log:
    log.write('unix time 10, process 22\\na list stopped at command 2 of 3 (op 6 Dispatch); 0x887A0006\\n')
"""
            with subprocess.Popen(args + ["watch", sys.executable, "-c", fake],
                                  stdout=subprocess.PIPE, text=True) as process:
                self.assertEqual(json.loads(process.stdout.readline())["status"], "watching")
                subprocess.check_output(args + ["capture"])
                process.communicate(timeout=40)
                self.assertEqual(process.returncode, 0)
            state = json.loads(subprocess.check_output(args + ["status"]))
            self.assertIn("launcher.log", state["missing"])
            self.assertIsNone(state["autosave"])
            self.assertNotIn("old", (folder / "crashes.log").read_text())
            crash = json.loads(subprocess.check_output(args + ["last-crash"]))
            self.assertEqual(crash["pid"], 22)
            self.assertEqual(crash["stopped"], ["2", "3", "op 6 Dispatch"])

    def test_missing_and_truncated(self):
        with tempfile.TemporaryDirectory() as temp:
            args = [sys.executable, str(CLI), "--session", temp, "last-crash"]
            self.assertEqual(subprocess.run(args, capture_output=True).returncode, 1)
            Path(temp, "crashes.log").write_text("unix time 2, process 5\n")
            self.assertFalse(json.loads(subprocess.check_output(args))["complete"])


if __name__ == "__main__":
    unittest.main()
