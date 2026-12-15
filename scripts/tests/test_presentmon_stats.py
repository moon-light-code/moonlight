"""Offline PresentMon tests. No capture or graphics hardware needed."""

from contextlib import redirect_stderr, redirect_stdout
import io
import json
from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import presentmon_stats


HEADER = "Application,ProcessID,SwapChainAddress,FrameTime,DisplayedTime\n"


def capture(*rows):
    return io.StringIO(HEADER + "".join(f"vodka.exe,12,0x1,{row}\n" for row in rows))


class PresentMonTests(unittest.TestCase):
    def test_display_and_frame_intervals_are_independent(self):
        result = presentmon_stats.analyze(capture("5,10", "5,NA", "5,0", "5,30"))
        self.assertEqual(result["rows"], 4)
        stats = result["intervals"]
        self.assertEqual(stats["FrameTime"]["average_fps"], 200)
        self.assertEqual(stats["DisplayedTime"]["count"], 2)
        self.assertEqual(stats["DisplayedTime"]["average_fps"], 50)
        self.assertEqual(stats["DisplayedTime"]["median_ms"], 20)
        self.assertIsNone(stats["DisplayedTime"]["low_1pct_fps"])
        self.assertIsNone(stats["DisplayedTime"]["low_0_1pct_fps"])

    def test_lows_and_hitches(self):
        rows = ["10,10"] * 989 + ["10,20"] * 9 + ["10,100", "10,130"]
        stats = presentmon_stats.analyze(capture(*reversed(rows)))["intervals"]["DisplayedTime"]
        self.assertEqual(stats["low_1pct_fps"], 50)
        self.assertEqual(stats["low_0_1pct_fps"], 10)
        self.assertEqual(stats["ge100_ms"], 2)
        self.assertEqual(stats["max_ms"], 130)

    def test_comparison_normalizes_hitches_and_excludes_missing_metrics(self):
        before = presentmon_stats.analyze(capture("NA,100", "NA,100"))
        after = presentmon_stats.analyze(capture(*(["10,100"] * 100)))
        report = presentmon_stats.compare(before, after)
        self.assertEqual(list(report["candidate_minus_baseline"]), ["DisplayedTime"])
        delta = report["candidate_minus_baseline"]["DisplayedTime"]
        self.assertEqual(delta["ge100_ms_per_minute"], 0)
        self.assertNotIn("ge100_ms", delta)
        self.assertIsNone(delta["low_1pct_fps"])

    def test_cli_comparison_direction(self):
        with tempfile.TemporaryDirectory() as folder:
            a, b = (Path(folder) / n for n in ("a.csv", "b.csv"))
            a.write_text(capture("20,20").getvalue(), encoding="utf-8")
            b.write_text(capture("10,10").getvalue(), encoding="utf-8")
            report = io.StringIO()
            with redirect_stdout(report):
                presentmon_stats.main([str(b), "--baseline", str(a)])
            delta = json.loads(report.getvalue())["candidate_minus_baseline"]["DisplayedTime"]
            self.assertEqual(delta["average_fps"], 50)
            self.assertEqual(delta["mean_ms"], -10)

    def test_mixed_streams_rejected(self):
        for key in ("other.exe,12,0x1", "vodka.exe,34,0x1", "vodka.exe,12,0x2"):
            data = capture("10,10").getvalue() + key + ",10,10\n"
            with self.assertRaisesRegex(ValueError, "swap chain"):
                presentmon_stats.analyze(io.StringIO(data))

    def test_invalid_inputs(self):
        for data in ("", HEADER, HEADER + "vodka.exe,12,0x1,10\n",
                     HEADER.replace("FrameTime", "DisplayedTime"),
                     HEADER.replace("DisplayedTime", "DisplayLatency")):
            with self.assertRaises(ValueError):
                presentmon_stats.analyze(io.StringIO(data))
        for row in ("10,NaN", "10,inf", "10,-1", "bad,10", "10,NA", "10,0"):
            with self.assertRaises(ValueError):
                presentmon_stats.analyze(capture(row))

    def test_cli_bom_and_numeric_output_only(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "frames.csv"
            path.write_text("DisplayedTime,ProcessID,Application,SwapChainAddress,MsBetweenPresents\n"
                            "20,1,vodka.exe,0xaa,10\n", encoding="utf-8-sig")
            report = io.StringIO()
            with redirect_stdout(report):
                presentmon_stats.main([str(path)])
            data = json.loads(report.getvalue())
            self.assertEqual(data["intervals"]["MsBetweenPresents"]["average_fps"], 100)
            self.assertNotIn("vodka.exe", report.getvalue())
            self.assertNotIn("frames.csv", report.getvalue())

    def assert_private_error(self, args, expected):
        out, err = io.StringIO(), io.StringIO()
        with redirect_stdout(out), redirect_stderr(err), self.assertRaises(SystemExit) as stop:
            presentmon_stats.main(args)
        self.assertEqual(stop.exception.code, 2)
        self.assertEqual(out.getvalue(), "")
        self.assertIn(expected, err.getvalue())
        self.assertNotIn("private-user", err.getvalue())
        self.assertNotIn("private-file.csv", err.getvalue())

    def test_inaccessible_capture_and_baseline_hide_paths(self):
        with tempfile.TemporaryDirectory(prefix="private-user") as folder:
            missing = str(Path(folder) / "private-file.csv")
            valid = Path(folder) / "valid.csv"
            valid.write_text(capture("10,10").getvalue(), encoding="utf-8")
            self.assert_private_error([missing], "cannot read capture")
            self.assert_private_error([str(valid), "--baseline", missing], "cannot read baseline")

    def test_bad_arguments_do_not_echo_private_values(self):
        self.assert_private_error(["capture.csv", "private-user/private-file.csv"], "arguments")
        self.assert_private_error(["--help=private-user"], "arguments")

    def test_bad_capture_preserves_safe_line_number(self):
        with tempfile.TemporaryDirectory(prefix="private-user") as folder:
            path = Path(folder) / "private-file.csv"
            path.write_text(capture("10,private-user").getvalue(), encoding="utf-8")
            self.assert_private_error([str(path)], "invalid DisplayedTime on line 2")


if __name__ == "__main__":
    unittest.main()
