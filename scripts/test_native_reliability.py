"""Unit tests for reliability evidence. Uses only synthetic rows in a temporary directory."""

from datetime import datetime, timedelta, timezone
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import Mock, patch
import sys

sys.dont_write_bytecode = True
spec = importlib.util.spec_from_file_location('reliability', Path(__file__).with_name('native-reliability.py'))
runner = importlib.util.module_from_spec(spec)
spec.loader.exec_module(runner)


class Processes(unittest.TestCase):
    @patch.object(runner.time, 'sleep')
    @patch.object(runner.time, 'perf_counter_ns')
    def test_idle_uses_an_integer_deadline(self, now, sleep):
        proc = Mock()
        proc.wait.side_effect = runner.subprocess.TimeoutExpired('test', 12)
        start = 8_000_000_249_266_000
        now.side_effect = [start, start + 12_000_000_000]
        self.assertEqual(runner.wait_idle(proc, 12), 12)
        sleep.assert_not_called()
        now.side_effect = [start, start + 11_999_000_000, start + 11_999_999_999, start + 12_000_000_001]
        self.assertEqual(runner.wait_idle(proc, 12), 12.000000001)
        self.assertEqual(sleep.call_count, 2)

    def test_gpui_requires_matching_trace(self):
        with tempfile.TemporaryDirectory() as root:
            trace = Path(root) / 'run.stderr'
            trace.write_text('krate-shell: renderer=native window=gpui\n')
            runner.check_stderr(trace, 'gpui')
            with self.assertRaises(RuntimeError):
                runner.check_stderr(trace, 'cpu')

    def test_idle_rejects_an_early_exit(self):
        with self.assertRaisesRegex(RuntimeError, 'early exit 0'):
            runner.wait_idle(Mock(returncode=0), 12)


    def test_process_group_and_reparented_children(self):
        rows = [(8, 1, 100, 8), (9, 8, 10, 9), (10, 9, 10, 10), (11, 1, 8, 11)]
        tree = runner.members(8, set(), rows)
        self.assertEqual(tree, {'8': 100, '9': 10, '10': 10})
        exited = [(9, 1, 11, 9), (12, 1, 20, 8), (11, 1, 8, 11)]
        self.assertEqual(runner.members(8, set(map(int, tree)), exited), {'9': 11, '12': 20})

    @patch.object(runner, 'WINDOWS', True)
    @patch.object(runner.desktop, 'powershell')
    def test_windows_descendants_after_exit(self, powershell):
        powershell.return_value = [
            dict(ProcessId=101, ParentProcessId=100, WorkingSetSize='5000000000', Born=5001),
            dict(ProcessId=102, ParentProcessId=101, WorkingSetSize='100', Born=5002),
            dict(ProcessId=103, ParentProcessId=100, WorkingSetSize='20', Born=500),
        ]
        self.assertEqual(runner.members(100, set(), runner.snapshot(5000)), {'101': 5000000000, '102': 100})

    @patch.object(runner, 'environment', return_value={})
    @patch.object(runner, 'snapshot', return_value=[(701, 1, 100, 701)])
    @patch.object(runner.desktop, 'Shell')
    @patch.object(runner.subprocess, 'Popen')
    def test_stalled_start_logs_before_cleanup(self, popen, shell, *_):
        proc = popen.return_value.__enter__.return_value
        proc.pid = 701
        proc.poll.return_value = None
        shell.return_value.line.side_effect = RuntimeError('control timed out')
        log = Mock()
        log.attach_mock(proc.kill, 'kill')
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            with self.assertRaisesRegex(RuntimeError, 'control timed out'):
                runner.session('shell', root, root, root, log, 1, '0123456789abcdef', 1)
        self.assertEqual(log.mock_calls[-3].args, ('failed',))
        self.assertEqual(log.mock_calls[-2].args, ('before_cleanup',))
        self.assertEqual(log.mock_calls[-2].kwargs['processes'], {'701': 100})
        self.assertEqual(log.mock_calls[-1][0], 'kill')

    def test_growth_versus_spike(self):
        self.assertTrue(runner.trend(list(range(100, 160)))['sustained'])
        self.assertTrue(runner.trend([120] * 5 + [130] * 5, within=True)['sustained'])
        self.assertFalse(runner.trend([120] * 59 + [200])['sustained'])
        self.assertFalse(runner.trend([120, 125, 130] * 20)['sustained'])


class Audit(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.out = Path(folder.name)
        self.rows = []
        self.seconds = 0
        token = '0123456789abcdef'
        build = dict(sha='a' * 40, cli_sha256='b' * 64, shell_sha256='c' * 64, assets={'app.json': 'd' * 64},
                     os='linux', arch='amd64')
        self.add('start', smoke_cycles=1, idle_seconds=1, pairs=10, metric='RSS', build=build, token=token)
        text = runner.note(token, 1)
        for n in (1, 2):
            path = self.out / f'{n:06d}.stderr'
            path.write_bytes(b'krate-shell: renderer=native window=cpu\n')
            self.add('open', cycle=n, pid=n, final=n == 2)
            self.add('loaded', value='' if n == 1 else text, agent='KrateNative/1 QuickJS')
            if n == 1:
                self.add('save', value=text, disk=text)
                for step in range(10):
                    self.add('idle', step=step, review=text, editor=text, resident_bytes_by_pid={'1': 100},
                             processes=1, total_bytes=100, idle_seconds=1)
            self.add('close', code=0, reply='ok', survivors={}, crashes=[], disk=text, stderr_sha256=runner.desktop.digest(path))
        self.add('finish', cycles=1)
        self.write()
        self.summary = self.out / 'summary.json'
        self.summary.write_text(json.dumps(runner.audit(self.out)), encoding='utf-8')

    def add(self, event, **row):
        utc = datetime(2026, 1, 1, tzinfo=timezone.utc) + timedelta(seconds=self.seconds)
        self.rows.append(dict(event=event, seconds=self.seconds, utc=utc.isoformat(), **row))
        self.seconds += 1

    def write(self):
        path = self.out / 'events.jsonl'
        path.write_text(''.join(json.dumps(row) + '\n' for row in self.rows), encoding='utf-8')

    def test_smoke_never_qualifies(self):
        with self.assertRaisesRegex(RuntimeError, 'smoke cannot'):
            runner.verify(self.out)
        self.rows[0].update(smoke_cycles=None)
        self.write()
        with self.assertRaisesRegex(RuntimeError, 'idle schedule'):
            runner.audit(self.out)

    def test_a_single_normal_cycle_is_too_short(self):
        self.rows[0].update(smoke_cycles=None, idle_seconds=runner.IDLE)
        for index, row in enumerate(self.rows):
            row['seconds'] = index * runner.IDLE
            row['utc'] = (datetime(2026, 1, 1, tzinfo=timezone.utc) + timedelta(seconds=row['seconds'])).isoformat()
            if row['event'] == 'idle':
                row.update(idle_seconds=runner.IDLE)
        self.write()
        with self.assertRaisesRegex(RuntimeError, 'incomplete two-hour'):
            runner.audit(self.out)

    def test_rejects_invalid_evidence(self):
        for index, change in [
                (-3, dict(value='old')), (3, dict(disk='lost')), (4, dict(review='old')),
                (4, dict(editor='other')), (4, dict(idle_seconds=0.2)), (4, dict(step=5)),
                (4, dict(processes=2)), (4, dict(total_bytes=101)), (4, dict(resident_bytes_by_pid={'2': 100})),
                (-2, dict(survivors={'12': 1})), (-2, dict(reply='')), (-2, dict(code=-11)),
                (-2, dict(crashes=['crash-1'])), (-2, dict(event='failed')), (-1, dict(seconds=7200))]:
            with self.subTest(change=change), patch.dict(self.rows[index], change):
                self.write()
                with self.assertRaises(RuntimeError):
                    runner.audit(self.out)

    def test_candidate_must_match(self):
        with self.assertRaisesRegex(RuntimeError, 'wrong candidate'):
            runner.verify(self.out, sha='b' * 40)

    def test_truncation(self):
        self.rows.pop()
        self.write()
        with self.assertRaisesRegex(RuntimeError, 'missing finish'):
            runner.audit(self.out)

    def test_summary_and_trace_must_match(self):
        self.summary.write_text('{}', encoding='utf-8')
        with self.assertRaisesRegex(RuntimeError, 'summary mismatch'):
            runner.verify(self.out)
        (self.out / '000002.stderr').write_bytes(b'wrong backend')
        with self.assertRaisesRegex(RuntimeError, 'check'):
            runner.audit(self.out)


if __name__ == '__main__':
    unittest.main()
