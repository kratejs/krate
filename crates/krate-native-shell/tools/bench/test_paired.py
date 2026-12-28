"""Paired capture controls. No GUI or release packages needed."""

from contextlib import nullcontext
import copy
from pathlib import Path
import tempfile
import unittest
from unittest.mock import Mock, patch

import desktop
import paired


class Pair(unittest.TestCase):
    def test_rejects_different_targets_or_same_build(self):
        a = {"target": "linux-amd64", "os_version": "test",
             "build": {"sha": "a", "shell": "1", "shell_sha256": "x", "cli_sha256": "y"},
             "fixture": {"app": "bench", "page_js_sha256": "z"}}
        b = copy.deepcopy(a)
        paired.check_builds(a, b, smoke=True)
        for key in a["build"]:
            with self.assertRaisesRegex(RuntimeError, "identical " + key):
                paired.check_builds(a, b, smoke=False)
            b["build"][key] += "2"
        paired.check_builds(a, b, smoke=False)
        b["target"] = "windows-amd64"
        with self.assertRaisesRegex(RuntimeError, "target"):
            paired.check_builds(a, b, smoke=True)

    def test_thresholds_include_equality_and_preserve_precision(self):
        baseline = dict(median_startup_ms=10, median_idle_bytes=1000)
        candidate = dict(median_startup_ms=11, median_idle_bytes=1100, p95_input_ms=100, p95_frame_ms=33)
        for key, check in paired.thresholds(baseline, candidate).items():
            self.assertTrue(check["pass"])
            over = {**candidate, key: candidate[key] + 0.001}
            self.assertFalse(paired.thresholds(baseline, over)[key]["pass"])
        self.assertEqual(paired.p95(range(1000, 0, -1)), 950)

    def test_full_run_has_separate_launch_input_and_idle_counts(self):
        programs = {name: (name, None) for name in paired.BUILDS}
        runs = {name: dict(startups=[], inputs=[], installed_files_bytes={"app": 42}) for name in programs}
        history = []

        def launch(name, app, page, dev):
            if not dev:
                history.append(name)
            return nullcontext((Mock(), {"first_paint_ms": 1}))

        def inputs(shell, times):
            return {"samples": [{"input_to_paint_ms": 8}] * (10 * times),
                    "burst": {"input_to_paint_ms": 500}}

        scroll = {"scheduled_slots": 300, "updates": [[0, 0], [1, 17], [299, 4984]],
                  "skipped_slots": 297, "update_intervals_ms": [17, 4967],
                  "paint_epoch_ms": [20, 5004], "frame_intervals_ms": [4984]}
        with patch.object(desktop, "launch", launch), patch.object(desktop, "inputs", inputs), \
             patch.object(desktop, "process_rows"), patch.object(paired.time, "sleep"), \
             patch.object(desktop, "tree", return_value={"total_resident_bytes": 1024}), \
             patch.object(paired, "paced_scroll", return_value=scroll):
            paired.capture(programs, runs, smoke=False)
        self.assertEqual(history, ["alpha", "candidate", "candidate", "alpha"] * 15)
        for run in runs.values():
            summary = paired.summarize(run, smoke=False)
            self.assertEqual(summary["inputs"], 1000)
            self.assertEqual(summary["idle_snapshots"], 5)
            self.assertEqual(summary["p95_input_ms"], 8)
            self.assertEqual(summary["starts"], 30)
            run["inputs"].pop()
            with self.assertRaisesRegex(RuntimeError, "counts"):
                paired.summarize(run, smoke=False)


class Pacing(unittest.TestCase):
    def test_keeps_slow_frames_and_separates_paints_from_updates(self):
        shell = Mock()
        trace = {"start_epoch_ms": 1000, "updates": [[0, 0], [1, 17], [3, 50], [5, 84]]}
        shell.query.side_effect = [10000, True, trace, 400]
        shell.paint.return_value = {"ended": 1090}
        log = [{"ended": t} for t in (900, 1006, 1021, 1090, 1095)]
        with patch.object(desktop, "content_frames", return_value=log):
            result = paired.paced_scroll(shell, 6)
        shell.paint.assert_called_once_with(1084)
        self.assertEqual(result["skipped_slots"], 2)
        self.assertEqual(result["frame_intervals_ms"], [15, 69])
        self.assertEqual(result["update_intervals_ms"], [17, 33, 34])

    def test_rejects_unpaced_or_partial_trace(self):
        for updates in ([[0, 0], [1, 1], [2, 34]], [[0, 0], [1, 17]]):
            shell = Mock()
            shell.query.side_effect = [10000, True, {"updates": updates}]
            with self.assertRaisesRegex(RuntimeError, "early|incomplete"):
                paired.paced_scroll(shell, 3)

    def test_incremental_log_rejects_clock_reversal_between_reads(self):
        with tempfile.TemporaryDirectory() as folder:
            log = Path(folder) / "frames"
            log.write_bytes(b'{"ended":9,"commands":1,"present":1}\n')
            _, offset, last = desktop.read_frames(log)
            with log.open("ab") as f:
                f.write(b'{"ended":8,"commands":1,"present":1}\n')
            with self.assertRaisesRegex(RuntimeError, "clock"):
                desktop.read_frames(log, offset, last)

    def test_cross_backend_comparison_allows_same_commit(self):
        a = {"target": "windows-amd64", "os_version": "10.0",
             "renderer": "webview", "window": "system",
             "build": {"sha": "a" * 40, "shell": "1", "shell_sha256": "x", "cli_sha256": "y"},
             "fixture": {"app": "bench", "page_js_sha256": "z"}}
        b = copy.deepcopy(a)
        b["renderer"] = "native"
        b["window"] = "cpu"
        paired.check_builds(a, b, smoke=False)
        b["renderer"] = "webview"
        b["window"] = "system"
        with self.assertRaisesRegex(RuntimeError, "identical sha"):
            paired.check_builds(a, b, smoke=False)

    def test_webview_paced_scroll_records_frame_intervals(self):
        shell = Mock()
        trace = {
            "start_epoch_ms": 1000,
            "updates": [[0, 0], [1, 17], [3, 50], [5, 84]],
            "paint_epoch_ms": [995, 1008.2, 1024.7, 1058.1, 1091.6],
        }
        shell.query.side_effect = [10000, True, trace, 400]
        result = paired.paced_scroll(shell, 6, renderer="webview")
        shell.paint.assert_not_called()
        self.assertEqual(result["skipped_slots"], 2)
        self.assertEqual(result["paint_source"], "raf-messagechannel")
        self.assertEqual(result["paint_epoch_ms"], [1008.2, 1024.7, 1058.1, 1091.6])
        self.assertEqual(result["frame_intervals_ms"], [16.5, 33.4, 33.5])

    def test_mixed_webview_and_native_paired_capture(self):
        programs = {
            "alpha": ("krate-shell", None, "webview", "system"),
            "candidate": ("krate-shell-native", None, "native", "cpu"),
        }
        runs = {name: dict(startups=[], inputs=[], installed_files_bytes={"app": 42}) for name in programs}
        seen_renderers = []

        def launch(binary, app, page, dev, renderer="native", window=None):
            seen_renderers.append((binary, page, dev, renderer, window))
            return nullcontext((Mock(), {"first_paint_ms": 5}))

        def fake_inputs(shell, times, renderer="native"):
            return {"samples": [{"input_to_paint_ms": 9}] * (10 * times),
                    "burst": {"input_to_paint_ms": 200}}

        scroll = {"scheduled_slots": 60, "updates": [[0, 0], [59, 984]],
                  "skipped_slots": 58, "update_intervals_ms": [984],
                  "paint_epoch_ms": [10, 994], "frame_intervals_ms": [984]}
        with patch.object(desktop, "launch", launch), patch.object(desktop, "inputs", fake_inputs), \
             patch.object(desktop, "process_rows"), patch.object(paired.time, "sleep"), \
             patch.object(desktop, "darwin_webkit_pids", return_value=set()), \
             patch.object(desktop, "tree", return_value={"total_resident_bytes": 2048}), \
             patch.object(paired, "paced_scroll", return_value=scroll):
            paired.capture(programs, runs, smoke=True)
        self.assertTrue(any(r[3] == "webview" and r[4] == "system" for r in seen_renderers))
        self.assertTrue(any(r[3] == "native" for r in seen_renderers))
        for run in runs.values():
            summary = paired.summarize(run, smoke=True)
            self.assertEqual(summary["inputs"], 10)
            self.assertEqual(summary["starts"], 1)


if __name__ == "__main__":
    unittest.main()
