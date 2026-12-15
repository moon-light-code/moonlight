from pathlib import Path
import json
import subprocess
import sys
import tempfile
import unittest

CLI = Path(__file__).resolve().parents[1] / "vodka_metrics.py"


class MetricsTest(unittest.TestCase):
    def test_follow_truncation(self):
        from unittest.mock import patch
        sys.path.insert(0, str(CLI.parent))
        import vodka_metrics
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            index = root / "index.json"
            index.write_text("{")
            log = root / "runtime.log"
            log.write_text("2026-12-13T12:00:00.000Z 60 fps, 16 ms/frame\n" * 3)
            states = iter(["{}", '{"status":"closed"}'])
            def update(_):
                index.write_text(next(states))
                log.write_text("2026-12-13T12:00:00.000Z host GPU device removed\n")
            with patch.object(vodka_metrics.time, "sleep", update), patch("builtins.print"):
                snapshot = vodka_metrics.collect(root, 2, True)
            self.assertEqual((snapshot["total"], snapshot["evicted"]), (1, 0))
            self.assertEqual(snapshot["events"][0]["kind"], "removed")

    def test_eviction(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            args = [sys.executable, str(CLI), "--session", directory, "--limit", "3"]
            self.assertEqual(json.loads(subprocess.check_output(args))["events"], [])
            lines = ["60.0 fps, 16.6 ms/frame", "Wait on gpu fence timed out after 500ms value 7",
                     "card wait ended what=relay ms=5543", "host GPU device removed"]
            (root / "launcher.log").write_text("".join("2026-12-13T12:00:00.000Z " + line + "\n"
                                                       for line in lines))
            result = json.loads(subprocess.check_output(args))
            self.assertEqual(result["evicted"], 1)
            self.assertEqual([row["kind"] for row in result["events"]], ["timeout", "wait", "removed"])
            self.assertEqual(result["events"][0]["fence"], 7)
            self.assertEqual(result, json.loads((root / "metrics.json").read_bytes()))


if __name__ == "__main__":
    unittest.main()
