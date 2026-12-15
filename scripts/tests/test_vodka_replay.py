from pathlib import Path
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, call

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from vodka_replay import capture, replay


class ReplayTest(unittest.TestCase):
    def test_local_capture(self):
        rd = Mock()
        rd.TargetControlMessageType = SimpleNamespace(Disconnected=1, NewCapture=2, Noop=3)
        control = rd.CreateTargetControl.return_value
        control.GetPID.return_value = 42
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            (root / "nested").mkdir()
            original = root / "nested" / ".." / "source.rdc"
            original.write_bytes(b"fixture")
            frame = SimpleNamespace(path=str(original), timestamp=9999999999, frameNumber=23)
            control.ReceiveMessage.side_effect = [
                SimpleNamespace(type=2), SimpleNamespace(type=3), SimpleNamespace(type=2, newCapture=frame)]
            result = capture(rd, root, 1, 42, 5, root.resolve())
            control.TriggerCapture.assert_called_once_with(1)
            self.assertEqual((root / result["file"]).read_bytes(), original.read_bytes())
            control.Shutdown.assert_called_once()
            control.ReceiveMessage.side_effect = [
                SimpleNamespace(type=3), SimpleNamespace(type=2, newCapture=frame)]
            with self.assertRaisesRegex(RuntimeError, "outside"):
                capture(rd, root, 1, 42, 5, root / "other")
            self.assertEqual(control.Shutdown.call_count, 2)

    def test_nested_actions_and_shutdown(self):
        rd = Mock()
        rd.ResultCode.Succeeded = 0
        rd.ActionFlags = SimpleNamespace(Drawcall=1, Dispatch=2, Copy=4, Clear=8)
        handle = rd.OpenCaptureFile.return_value
        handle.OpenFile.return_value = 0
        handle.DriverName.return_value = "D3D12"
        controller = Mock()
        handle.OpenCapture.return_value = (0, controller)
        child = SimpleNamespace(eventId=7, flags=2, children=[])
        controller.GetRootActions.return_value = [SimpleNamespace(eventId=3, flags=0, children=[child])]
        result = replay(rd, Path("test/sample.rdc"), 2)
        self.assertEqual(result["actions"], {"Dispatch": 1})
        self.assertEqual(controller.SetFrameEvent.call_args_list, [call(0, True), call(7, True)] * 2)
        controller.Shutdown.assert_called_once()
        handle.DriverName.return_value = "Vulkan"
        with self.assertRaises(ValueError):
            replay(rd, Path("test/sample.rdc"), 1)
        self.assertEqual(handle.Shutdown.call_count, 2)


if __name__ == "__main__":
    unittest.main()
