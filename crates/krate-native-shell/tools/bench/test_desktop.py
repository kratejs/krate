"""Run with python -B test_desktop.py. No desktop or external binaries needed."""

import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import Mock, patch

import desktop


class ProcessTree(unittest.TestCase):
    @patch.object(desktop.sys, "platform", "darwin")
    @patch.object(desktop, "output", return_value="11 10 4\n10 1 7\n1 0 20\n12 11 2\n13 1 15")
    def test_rss_includes_grandchild_not_sibling(self, _):
        tree = desktop.tree(10, desktop.process_rows())
        self.assertEqual(tree["resident_bytes_by_pid"], {10: 7168, 11: 4096, 12: 2048})
        self.assertEqual(tree["total_resident_bytes"], 13312)

    @patch.object(desktop.sys, "platform", "win32")
    @patch.object(desktop, "output")
    def test_windows_working_set_is_already_bytes(self, output):
        output.return_value = json.dumps([
            {"ProcessId": 101, "ParentProcessId": 7, "WorkingSetSize": "5400000000"},
            {"ProcessId": 102, "ParentProcessId": 101, "WorkingSetSize": 1234},
            {"ProcessId": 103, "ParentProcessId": 7, "WorkingSetSize": None},
        ])
        tree = desktop.tree(101, desktop.process_rows())
        self.assertEqual(tree["total_resident_bytes"], 5400001234)

    def test_missing_process_fails(self):
        with self.assertRaisesRegex(RuntimeError, "resident memory"):
            desktop.tree(10, [(11, 10, 4096)])


class Pictures(unittest.TestCase):
    def test_first_paint_and_changed_picture(self):
        with tempfile.TemporaryDirectory() as folder:
            log = Path(folder) / "frames"
            log.write_bytes(b'{"mark":"renderer"}\n'
                            b'{"ended":1,"commands":0,"present":1}\n'
                            b'{"ended":2,"commands":1,"present":0}\n'
                            b'{"ended":3,"commands":1,"present":1,"resolves":0,"rasters":0}\n'
                            b'{"ended":4,"commands":1,"present":1,"resolves":1}\n'
                            b'{"ended":')
            shell = desktop.Shell(Mock(stdout=[], poll=lambda: None), log)
            shell.wait = lambda check, label: check()
            self.assertEqual(shell.paint(0)["ended"], 3)
            self.assertEqual(shell.paint(0, changed=True)["ended"], 4)
            self.assertIsNone(shell.paint(5))
            with log.open("ab") as out:
                out.write(b'5,"commands":2,"present":1,"resolves":1}\n')
            self.assertEqual(shell.paint(5)["ended"], 5)

    def test_input_accepts_new_pixels_without_a_second_layout(self):
        with tempfile.TemporaryDirectory() as folder:
            log = Path(folder) / "frames"
            log.write_bytes(b'{"ended":5,"commands":22,"present":0,"resolves":1,"rasters":0}\n'
                            b'{"ended":6,"commands":22,"present":1,"resolves":0,"rasters":0}\n'
                            b'{"ended":7,"commands":22,"present":1,"resolves":0,"rasters":2}\n'
                            b'{"ended":8,"commands":32,"present":1,"resolves":1,"rasters":0}\n')
            shell = desktop.Shell(Mock(stdout=[], poll=lambda: None), log)
            shell.wait = lambda check, label: check()
            self.assertEqual(shell.paint(4, changed=True)["ended"], 7)
            self.assertEqual(shell.paint(7.5, changed=True)["ended"], 8)

    def test_rejects_invalid_clock(self):
        with tempfile.TemporaryDirectory() as folder:
            log = Path(folder) / "frames"
            log.write_bytes(b'{"ended":3,"commands":2,"present":1}\n'
                            b'{"ended":2,"commands":2,"present":1}\n')
            with self.assertRaisesRegex(RuntimeError, "clock"):
                desktop.content_frames(log)

    def test_rejects_no_op_input(self):
        shell = Mock()
        shell.query.return_value = {"start": 1234, "ok": False}
        with self.assertRaisesRegex(RuntimeError, "expected DOM"):
            desktop.inputs(shell, 1)
        shell.paint.assert_not_called()

    def test_rejects_dispatch_before_previous_handoff(self):
        for offset in (-4.504, 0):
            with self.subTest(offset=offset):
                shell = Mock()
                shell.query.side_effect = [{"start": 100, "ok": True}, {"start": 117 + offset, "ok": True}]
                shell.paint.return_value = {"ended": 117}
                with self.assertRaisesRegex(RuntimeError, "overlaps the previous handoff"):
                    desktop.inputs(shell, 1)
                shell.paint.assert_called_once_with(100, changed=True)

    def test_rejects_zero_length_input(self):
        shell = Mock()
        shell.query.return_value = {"start": 100, "ok": True}
        shell.paint.return_value = {"ended": 100.0001}
        with self.assertRaisesRegex(RuntimeError, "invalid dispatch"):
            desktop.inputs(shell, 1)

    def test_waits_for_page_clock_before_dispatching_next_input(self):
        shell = Mock()
        events = [{"start": 100 + i * 20, "ok": True} for i in range(15)]
        shell.query.side_effect = [events[0], False, True, *events[1:]]
        shell.wait.side_effect = lambda check, label: self.assertTrue(check())
        shell.paint.side_effect = [{"ended": 117.847 + i * 20} for i in range(15)]
        result = desktop.inputs(shell, 1)
        queries = [c.args[0] for c in shell.query.call_args_list]
        self.assertEqual(queries[2], "performance.timeOrigin + performance.now() > 117.847")
        self.assertEqual(queries[1], f"({queries[2]}) ? {queries[3]} : false")
        self.assertEqual(queries[3], "krateBench.input('click')")
        self.assertEqual(shell.paint.call_count, 15)
        self.assertEqual(result["samples"][1]["dispatch_epoch_ms"], 120)
        self.assertEqual(result["samples"][1]["input_to_paint_ms"], 17.847)

    def test_inputs_validate_resets_and_count_burst_separately(self):
        shell = Mock()
        shell.query.side_effect = [{"start": 1234.125 + i * 20, "ok": True} for i in range(15)]
        shell.paint.side_effect = [{"ended": 1244.625 + i * 20} for i in range(15)]
        result = desktop.inputs(shell, 1)
        self.assertEqual(len(result["samples"]), 10)
        self.assertEqual(result["burst"]["name"], "burst200")
        self.assertEqual(result["burst"]["input_to_paint_ms"], 10.5)
        self.assertEqual(shell.paint.call_count, 15)
        shell.paint.assert_called_with(1514.125, changed=True)

    def test_scroll_excludes_hydration(self):
        shell = Mock()
        shell.query.side_effect = [10000, True, 10000, [20, 36, 52], [1000, 128]]
        with patch.object(desktop, "content_frames", return_value=[
                {"ended": 1010}, {"ended": 1044}, {"ended": 1060}]):
            result = desktop.scroll(shell, rate=4000, duration=32)
        self.assertEqual(result["raf_epoch_ms"], [1020, 1036, 1052])
        self.assertEqual(result["paint_epoch_ms"], [1044, 1060])
        self.assertEqual(result["frame_intervals_ms"], [16])


class WebViewSupport(unittest.TestCase):
    def test_profile_cleanup_waits_for_webview_shutdown(self):
        with tempfile.TemporaryDirectory() as parent:
            remove = desktop.shutil.rmtree
            errors = []
            for code in (32, 145):
                error = OSError("WebView2 still closing")
                error.winerror = code
                errors.append(error)

            def releasing(path):
                if errors:
                    raise errors.pop()
                remove(path)

            with patch.object(desktop.shutil, "rmtree", side_effect=releasing), patch.object(desktop.time, "sleep"):
                with desktop.launch_directory(parent) as directory:
                    self.assertTrue(Path(directory).is_dir())
                self.assertFalse(Path(directory).exists())


    def test_normalize_target_and_traces(self):
        self.assertEqual(desktop.normalize_target("native", None), ("native", "cpu"))
        self.assertEqual(desktop.normalize_target("native", "gpui"), ("native", "gpui"))
        self.assertEqual(desktop.normalize_target("webview", None), ("webview", "system"))
        self.assertEqual(desktop.trace_for("webview"), "renderer=webview window=system")
        self.assertEqual(desktop.trace_for("native", "gpui"), "renderer=native window=gpui")
        with self.assertRaises(ValueError):
            desktop.normalize_target("webview", "cpu")
        with self.assertRaises(ValueError):
            desktop.normalize_target("native", "system")

    def test_tree_includes_extra_xpc_pids_without_double_counting(self):
        rows = [(10, 1, 5000), (11, 10, 2000), (20, 1, 3000), (21, 20, 1000), (30, 1, 9000)]
        snap = desktop.tree(10, rows, extra_pids=(11, 20))
        self.assertEqual(snap["resident_bytes_by_pid"], {10: 5000, 11: 2000, 20: 3000, 21: 1000})
        self.assertEqual(snap["total_resident_bytes"], 11000)
        self.assertEqual(snap["included_xpc_pids"], [20, 21])

    def test_webview_first_paint_accepts_fcp_and_rejects_early_clock(self):
        shell = desktop.Shell(Mock(stdout=[], poll=lambda: None), Path("unused"))
        shell.line = Mock(return_value="ready")
        shell.query = Mock(side_effect=[RuntimeError("loading"), {"source": "first-contentful-paint", "epoch_ms": 1250.5}])
        shell.wait = lambda check, label: check() or check()
        first = shell.webview_first_paint(1000.0)
        self.assertEqual(first, {"ended": 1250.5, "source": "first-contentful-paint"})

        shell2 = desktop.Shell(Mock(stdout=[], poll=lambda: None), Path("unused"))
        shell2.line = Mock(return_value="ready")
        shell2.query = Mock(return_value={"source": "first-paint", "epoch_ms": 999.0})
        shell2.wait = lambda check, label: check()
        with self.assertRaisesRegex(RuntimeError, "precedes spawn"):
            shell2.webview_first_paint(1000.0)

    def test_ready_webview_rejects_native_user_agent(self):
        shell = desktop.Shell(Mock(stdout=[], poll=lambda: None), Path("unused"))
        shell.wait = lambda check, label: check()
        shell.query = Mock(side_effect=[12.0, ["/work/", 1280, 800, 1, "Mozilla/5.0 AppleWebKit/605.1.15"], True])
        viewport, agent = shell.ready_webview("/work/", already_ready=True)
        self.assertEqual(viewport, {"width_css_px": 1280, "height_css_px": 800, "device_pixel_ratio": 1})
        self.assertIn("AppleWebKit", agent)

        shell2 = desktop.Shell(Mock(stdout=[], poll=lambda: None), Path("unused"))
        shell2.wait = lambda check, label: check()
        shell2.query = Mock(side_effect=[12.0, ["/work/", 1280, 800, 1, "KrateNative/0.7"], True])
        with self.assertRaisesRegex(RuntimeError, "unexpected webview"):
            shell2.ready_webview("/work/", already_ready=True)

    def test_webview_inputs_use_input_and_paint_and_enforce_monotonicity(self):
        shell = Mock()
        shell.query.side_effect = [
            {"start": 1000.0 + i * 25, "end": 1012.5 + i * 25, "ok": True}
            for i in range(15)
        ]
        result = desktop.inputs(shell, 1, renderer="webview")
        self.assertEqual(len(result["samples"]), 10)
        self.assertEqual(result["samples"][0]["input_to_paint_ms"], 12.5)
        self.assertEqual(result["samples"][0]["paint_source"], "raf-messagechannel")
        self.assertEqual(result["burst"]["name"], "burst200")
        self.assertIn("krateBench.inputAndPaint('click')", shell.query.call_args_list[0].args[0])
        shell.paint.assert_not_called()

        bad = Mock()
        bad.query.return_value = {"start": 100.0, "end": 100.0, "ok": True}
        with self.assertRaisesRegex(RuntimeError, "invalid dispatch"):
            desktop.inputs(bad, 1, renderer="webview")

    def test_webview_scroll_uses_paint_times(self):
        shell = Mock()
        shell.query.side_effect = [
            10000, True, 10000,
            ([20, 36, 52], [1010.0, 1025.0, 1041.5, 1058.0]),
            [1000.0, 128],
        ]
        result = desktop.scroll(shell, rate=4000, duration=32, renderer="webview")
        self.assertEqual(result["raf_epoch_ms"], [1020.0, 1036.0, 1052.0])
        self.assertEqual(result["paint_epoch_ms"], [1025.0, 1041.5, 1058.0])
        self.assertEqual(result["frame_intervals_ms"], [16.5, 16.5])

    def test_binaries_accepts_krate_shell_for_webview(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            suffix = ".exe" if desktop.sys.platform == "win32" else ""
            cli = root / ("krate" + suffix)
            shell = root / ("krate-shell" + suffix)
            cli.write_bytes(b"cli")
            shell.write_bytes(b"shell")
            doctor = json.dumps({"shell": "krate-shell 0.7.0 (rust)", "os": "windows", "arch": "amd64"})
            with patch.object(desktop, "output", side_effect=[doctor, "krate v0.7.0 (rust)"]):
                got_cli, got_shell, _, identity = desktop.binaries(root, "a" * 40, renderer="webview")
            self.assertEqual(got_cli, cli.resolve())
            self.assertEqual(got_shell, shell.resolve())
            self.assertEqual(identity["shell"], "krate-shell 0.7.0 (rust)")


if __name__ == "__main__":
    unittest.main()
