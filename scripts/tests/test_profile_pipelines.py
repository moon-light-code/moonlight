"""Synthetic profile tests. Never require a GPU, cache, or game."""

from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import profile_pipelines as profile


class PipelineProfileTests(unittest.TestCase):
    def test_costs_belong_to_whole_pipeline_once(self):
        def job(source, pixel, action, time, bias="0"):
            return dict(first=source, kind="mesh", pso=source + pixel, pixel=pixel,
                        action=action, driver_us=str(time), bias=bias, clamp_bits="0", slope_bits="0")

        rows = list(profile.summarize(
            [dict(source="a", variant="base", translation_us="42")],
            [job("b", "", "load", 5), job("a", "p", "make", 10),
             job("a", "p", "shared", 0, "1"), job("a", "q", "make", 5)]))
        self.assertEqual([r["source"] for r in rows], ["a", "b"])
        a, b = rows
        self.assertEqual((a["driver_us"], a["translation_us"], a["max_us"]), (15, "42", 10))
        self.assertEqual((a["requests"], a["makes"], a["reuses"]), (3, 2, 1))
        self.assertEqual((a["pixels"], a["states"], a["variants"]), (2, 2, 2))
        self.assertEqual((a["share_pct"], b["cumulative_pct"]), (75, 100))
        self.assertEqual((b["loads"], b["pixels"], b["translation_us"]), (1, 0, ""))

    def test_partial_record_waits_for_newline(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "in.csv"
            path.write_bytes(b"a,b\n1,2\n3,4")
            self.assertEqual(list(profile.read_rows(path)), [{"a": "1", "b": "2"}])

    def test_disassembly_excludes_comments_and_declarations(self):
        self.assertEqual(profile.instruction_counts("""
; outside
define void @main() {
  br label %2
; <label>:2             ; preds = %2, %0
  %3 = add i32 %1, 5
  br i1 %3, label %2, label %4
; <label>:4
  ret void
}
declare void @other()
"""), (4, 2, 1))
