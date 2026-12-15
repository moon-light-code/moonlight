import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

CLI = Path(__file__).resolve().parents[1] / "vodka_report.py"


class ReportTest(unittest.TestCase):
    def test_invalid_rows_and_replaced_outputs(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            stamp = "2026-12-13T12:00:00.1234567Z"
            (root / "index.json").write_text('{"crash": [1], "missing": 7}')
            (root / "windows.json").write_text('[null]')
            (root / "metrics.json").write_text(json.dumps({"events": [
                {}, None, dict(kind="wait", utc=stamp[:-1]), dict(utc=stamp),
                dict(kind="timing", utc=stamp, ms=1, fps="bad"), dict(kind="wait", utc=stamp)]}))
            original = root / "original"
            original.write_text("preserved")
            (root / "report.json").hardlink_to(original)
            subprocess.check_output([sys.executable, str(CLI), "--session", temp])
            self.assertEqual(original.read_text(), "preserved")
            report = json.loads((root / "report.json").read_bytes())
            self.assertEqual(report["timeline"], [dict(kind="wait", utc=stamp[:-2] + "+00:00")])
            self.assertEqual(report["unavailable"], ["index.json", "metrics.json", "windows.json"])

    def test_timeline_and_partial_inputs(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            args = [sys.executable, str(CLI), "--session", temp]
            subprocess.check_output(args)
            self.assertIn("index.json", json.loads((root / "report.json").read_bytes())["unavailable"])
            (root / "index.json").write_text(json.dumps({
                "session": "<script>", "crash": {"pid": 123, "timestamp": 20,
                "reason": ["0x887A0006"], "complete": True}}))
            (root / "metrics.json").write_text(json.dumps({"events": [
                dict(utc="1970-01-01T00:00:12Z", kind="timing", fps=50, ms=20)]}))
            (root / "windows.json").write_text(json.dumps([
                dict(utc="1970-01-01T00:00:10.0000000Z", ProviderName="Display", Id=153, RecordId=9)]))
            (root / "captures").mkdir()
            (root / "captures/test image.png").touch()
            subprocess.check_output(args)
            page = (root / "report.html").read_text(encoding="utf-8")
            self.assertNotIn("<script>", page)
            self.assertIn("test%20image.png", page)
            self.assertEqual(page.count("<svg"), 2)
            report = json.loads((root / "report.json").read_bytes())
            self.assertEqual([e["kind"] for e in report["timeline"]], ["windows", "timing", "crash"])
            self.assertIn("Device hung", report["triage"][0])
            self.assertNotIn("watchdog", report["crash"])
            (root / "index.json").write_text(json.dumps({"crash": dict(timestamp=25, pid=27, complete=True)}))
            (root / "crashes.log").write_text(
                "unix time 20, process 123\nold\nunix time 25, process 27\n"
                "card wait for the relay exceeded LARP_CARD_WAIT_BOUND_S after 30 s, "
                "submissions started 315610, finished 315598\n")
            subprocess.check_output(args)
            report = json.loads((root / "report.json").read_bytes())
            self.assertIn("Submissions outstanding: 12", report["triage"][0])


if __name__ == "__main__":
    unittest.main()
