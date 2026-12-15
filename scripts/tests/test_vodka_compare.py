import sys
from pathlib import Path
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from vodka_compare import compare, run_case, summarize


class CompareTest(unittest.TestCase):
    def test_timeout(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            case = run_case(root / "case", [sys.executable, "-c", "import time; time.sleep(10)"],
                            root / "input", None, 0, timeout=.2)
            self.assertTrue(case["timed_out"])
            self.assertEqual(compare(case, case)["status"], "inconclusive")

    def test_isolated_runs(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            seed = root / "seed"
            seed.mkdir()
            (seed / "profile").write_text("original")
            script = root / "input"
            script.write_text("f10 press A")
            program = """
from pathlib import Path
import os, sys
assert Path(os.environ['LARP_INPUT_SCRIPT']).read_text() == 'f10 press A'
profile = Path(os.environ['LARP_DATA_DIR']) / 'profile'
assert profile.read_text() == 'original'
profile.write_text('played')
print('10 fps, 100 ms/frame')
print('50 fps, ' + sys.argv[1] + ' ms/frame')
"""
            a, b = [run_case(root / key, [sys.executable, "-c", program, ms], script, seed, 1)
                    for key, ms in [("A", "20"), ("B", "18")]]
            self.assertEqual(summarize([a, b])["median_ms"], 19)
            self.assertAlmostEqual(summarize([a, b])["stdev_ms"], 2 ** .5)
            self.assertEqual(compare(a, b)["delta_median_ms"], -2)
            self.assertEqual((seed / "profile").read_text(), "original")
            self.assertEqual(compare(a, dict(b, samples=0))["status"], "inconclusive")
            self.assertEqual(compare(a, dict(b, exit_code=1))["status"], "inconclusive")


if __name__ == "__main__":
    unittest.main()
