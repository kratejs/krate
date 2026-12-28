#!/usr/bin/env python3
"""Run the C4.3 native note loop or verify a completed two-hour run."""

import argparse
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import re
import secrets
import shutil
import signal
import statistics
import subprocess
import sys
import tempfile
import time

HERE = Path(__file__).resolve().parent
sys.dont_write_bytecode = True
sys.path.insert(0, str(HERE.parent / 'crates/krate-native-shell/tools/bench'))
import desktop

DURATION = 7200
IDLE = 12
PAIRS = 10
APP = 'org.krate.reliability'
WINDOWS = sys.platform == 'win32'
MAC = sys.platform == 'darwin'


def require(ok, message):
    if not ok:
        raise RuntimeError(message)


def build(root, args):
    suffix = '.exe' if WINDOWS else ''
    cli = args.bin / ('krate' + suffix)
    if not cli.is_file():
        cli = args.bin / ('krate-rs' + suffix)
    shell = args.bin / ('krate-shell-native' + suffix)
    doctor = json.loads(desktop.output(shell, '--doctor'))
    version = desktop.output(cli, '--version')
    require('(rust)' in version and '(rust)' in doctor['shell'] and doctor['renderers']['native'],
            'need the Rust CLI and native shell')
    project = root / 'fixture'
    shutil.copytree(HERE / 'fixtures/reliability-note', project)
    for name in ('app', 'core', 'runtime'):
        source = args.packages / name
        dest = project / 'node_modules/@krate' / name
        shutil.copytree(source / 'dist', dest / 'dist')
        shutil.copyfile(source / 'package.json', dest / 'package.json')
    subprocess.run([cli, 'native', 'build', '.', '--renderer', 'native', '--window', args.window, '--shell', shell],
                   cwd=project, check=True, timeout=120)
    app = project / 'dist-native/app'
    manifest = json.loads((app / 'app.json').read_text(encoding='utf-8'))
    require(manifest['appId'] == APP and manifest['renderer'] == 'native'
            and manifest['rendererWindow'] == args.window and not manifest['debug'], 'wrong native app')
    metadata = dict(window=args.window, sha=args.sha, os=doctor['os'], arch=doctor['arch'], os_version=doctor.get('osVersion'),
                    hardware=desktop.hardware(), cli=version, shell=doctor['shell'],
                    cli_sha256=desktop.digest(cli), shell_sha256=desktop.digest(shell),
                    assets={p.relative_to(app).as_posix(): desktop.digest(p)
                            for p in sorted(app.rglob('*')) if p.is_file()})
    return app, shell, metadata


def environment(home):
    env = os.environ.copy()
    env.pop('KRATE_NATIVE_WINDOW', None)
    if sys.platform == 'linux':
        require(env.get('DISPLAY'), 'Linux requires X11')
        env.setdefault('XAUTHORITY', str(Path.home() / '.Xauthority'))
    for key in ('HOME', 'USERPROFILE', 'APPDATA', 'LOCALAPPDATA', 'TMP', 'TEMP', 'TMPDIR',
                'XDG_DATA_HOME', 'XDG_CONFIG_HOME', 'XDG_CACHE_HOME', 'XDG_STATE_HOME', 'KRATE_CRASH_DIR'):
        env[key] = str(home)
    if MAC:
        env['XDG_RUNTIME_DIR'] = str(home)
    env['KRATE_RENDERER_TRACE'] = '1'
    return env


def snapshot(start):
    # Windows remembers a parent's PID even after its death and PID reuse.
    # Exclude unrelated older processes before traversing the process tree.
    if WINDOWS:
        rows = desktop.powershell(
            "Get-CimInstance Win32_Process -Property ProcessId,ParentProcessId,WorkingSetSize,CreationDate"
            " | Where-Object { $_.CreationDate }"
            " | Select-Object ProcessId,ParentProcessId,WorkingSetSize,"
            "@{n='Born';e={([DateTimeOffset]$_.CreationDate).ToUnixTimeMilliseconds()}}")
        return [(int(p['ProcessId']), int(p['ParentProcessId']), int(p['WorkingSetSize'] or 0), None)
                for p in rows if p['Born'] >= start - 1000]
    rows = desktop.output('ps', '-axo', 'pid=,ppid=,rss=,pgid=').splitlines()
    return [(p, parent, rss * 1024, group) for p, parent, rss, group in (map(int, r.split()) for r in rows)]


def members(root, seen, rows):
    # Track observed descendants across reparenting. A private process group
    # catches unseen Unix children even if their parent already exited.
    found = {root, *seen}
    while True:
        extra = {p for p, parent, _, group in rows if parent in found or group == root} - found
        if not extra:
            return {str(p): size for p, _, size, _ in rows if p in found}
        found.update(extra)


def note(token, number):
    return f'Café 🦀 {token} / {number:06d}' if number else ''


class Log:
    def __init__(self, file):
        self.file = file
        self.start = time.monotonic()
        self.first_open = None
        self.closed = None

    def elapsed(self):
        return time.monotonic() - self.start

    def __call__(self, event, **data):
        row = dict(event=event, seconds=self.elapsed(), utc=datetime.now(timezone.utc).isoformat(), **data)
        if event == 'open' and self.first_open is None:
            self.first_open = row['seconds']
        if event == 'close':
            self.closed = row['seconds']
        self.file.write(json.dumps(row, allow_nan=False) + '\n')
        self.file.flush()
        os.fsync(self.file.fileno())


def state(s, route, status, field):
    value = s.wait(lambda: s.query(f"""(() => {{
        const status = document.getElementById('status')?.textContent;
        const errors = globalThis.__krateErrs || [];
        if (errors.length || status === 'Mismatch') throw Error('page error ' + status + ' ' + errors);
        if (location.pathname !== '{route}' || !({status})) return false;
        return [{field}];
    }})()"""), route + ' ' + status)
    return value[0]


def loaded(s):
    return state(s, '/', "status === 'Loaded'", "document.getElementById('note').value")


def edit(s, text):
    s.query(f"""(() => {{
        const input = document.getElementById('note');
        input.focus();
        input.value = {json.dumps(text)};
        input.dispatchEvent(new InputEvent('input', {{ bubbles:true, data: input.value, inputType:'insertText' }}));
        document.getElementById('save').click();
        return true;
    }})()""")
    return state(s, '/', "status === 'Saved'", "document.getElementById('note').value")


def wait_idle(proc, idle):
    # On Windows the process wait rounds to milliseconds. A floating-point
    # subtraction of absolute timestamps can also put an exact 12 s wait
    # just below 12. Measure an integer interval before converting to seconds.
    start = time.perf_counter_ns()
    target = idle * 1_000_000_000
    try:
        proc.wait(timeout=idle)
    except subprocess.TimeoutExpired:
        elapsed = time.perf_counter_ns() - start
        while elapsed < target:
            time.sleep((target - elapsed) / 1_000_000_000)
            elapsed = time.perf_counter_ns() - start
        return elapsed / 1_000_000_000
    raise RuntimeError(f'early exit {proc.returncode} during idle')


def session(shell, app, home, out, log, cycle, token, idle, window='cpu', final=False):
    previous = note(token, cycle - 1)
    text = note(token, cycle)
    path = (home / 'Library/Application Support' if MAC else home) / APP / 'note.txt'
    stderr = out / f'{cycle:06d}.stderr'
    seen = set()
    launched = time.time_ns() // 1_000_000
    with stderr.open('xb') as err, subprocess.Popen(
            [shell, '--dev', app], cwd=home, env=environment(home), start_new_session=not WINDOWS,
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=err, encoding='utf-8', bufsize=1) as proc:
        pid = proc.pid
        phase = 'open'
        try:
            log('open', cycle=cycle, pid=pid, final=final)
            s = desktop.Shell(proc, None)
            require(s.line() == 'ready', 'shell not ready')
            phase = 'read'
            actual = loaded(s)
            agent = s.query('navigator.userAgent')
            if WINDOWS:
                require('Windows NT' in agent and 'Linux' not in agent, 'wrong Windows user agent ' + agent)
            log('loaded', value=actual, agent=agent)
            require('KrateNative/' in agent and 'QuickJS' in agent, 'unexpected backend ' + agent)
            require(actual == previous, f'reopened {actual!r}, expected {previous!r}')
            if not final:
                phase = 'save'
                saved = edit(s, text)
                disk = path.read_bytes().decode('utf-8')
                log('save', value=saved, disk=disk)
                require(saved == disk == text, 'save mismatch')
                for step in range(PAIRS):
                    phase = f'review {step}'
                    s.query("(document.getElementById('review').click(), true)")
                    review = state(s, '/review', "document.getElementById('saved')?.textContent",
                                   "document.getElementById('saved').textContent")
                    require(review == text, f'review returned {review!r}')
                    phase = f'editor {step}'
                    s.query("(document.getElementById('edit').click(), true)")
                    editor = loaded(s)
                    require(editor == text, f'editor returned {editor!r}')
                    phase = f'idle {step}'
                    seconds = wait_idle(proc, idle)
                    sizes = members(pid, seen, snapshot(launched))
                    seen.update(map(int, sizes))
                    log('idle', step=step, review=review, editor=editor, idle_seconds=seconds,
                        resident_bytes_by_pid=sizes, total_bytes=sum(sizes.values()), processes=len(sizes))
                    require(sizes.get(str(pid), 0) > 0, 'shell exited or lost its working set')
                    require(idle <= seconds <= idle + 2, 'interrupted idle interval')
                require(loaded(s) == text, 'idle state changed')
            phase = 'quit'
            proc.stdin.write('quit\n')
            proc.stdin.flush()
            reply = s.line()
            code = proc.wait(timeout=120)
            remaining = members(pid, seen, snapshot(launched))
            disk = path.read_bytes().decode('utf-8')
            crashes = [str(p.relative_to(home)) for p in home.rglob('*')
                       if p.name.startswith('crash-') or (p.name.startswith('pending-') and p.stat().st_size)]
            log('close', reply=reply, code=code, survivors=remaining, crashes=crashes, disk=disk,
                stderr_sha256=desktop.digest(stderr))
            require(reply == 'ok' and code == 0, 'abnormal quit')
            require(not remaining and not crashes, f'survivors {remaining}, crashes {crashes}')
            require(disk == (previous if final else text), 'save lost after quit')
            check_stderr(stderr, window)
        except BaseException as error:
            try:
                log('failed', cycle=cycle, phase=phase, reason=repr(error), exit=proc.poll())
                log('before_cleanup', processes=members(pid, seen, snapshot(launched)))
                for p in home.rglob('*'):
                    if p.is_file() and p.name.startswith(('crash-', 'pending-')):
                        shutil.copyfile(p, out / p.name)
            finally:
                if proc.poll() is None:
                    proc.kill()
                    proc.wait(timeout=120)
            raise


def check_stderr(path, window):
    output = path.read_text(encoding='utf-8', errors='replace')
    require(re.search(rf'renderer=native window={window}(?:\s|$)', output) and 'panicked at' not in output, 'check ' + str(path))


def run(args):
    args.out.mkdir(parents=True)
    with tempfile.TemporaryDirectory(prefix='kr-', dir='/tmp' if MAC else None) as root:
        app, shell, metadata = build(Path(root), args)
        home = Path(root) / 'home'
        home.mkdir(mode=0o700)
        idle = IDLE if not args.cycles else 1
        token = secrets.token_hex(8)
        with (args.out / 'events.jsonl').open('x', encoding='utf-8') as f:
            log = Log(f)
            log('start', token=token, smoke_cycles=args.cycles, idle_seconds=idle, pairs=PAIRS,
                build=metadata, metric='working set' if WINDOWS else 'RSS', control='--dev, DOM InputEvent and click')
            n = 0
            while True:
                n += 1
                session(shell, app, home, args.out, log, n, token, idle, args.window)
                elapsed = log.closed - log.first_open
                print(f'{n} closed after {elapsed:.1f}s', flush=True)
                if (n == args.cycles if args.cycles else elapsed >= DURATION):
                    break
            session(shell, app, home, args.out, log, n + 1, token, idle, args.window, final=True)
            log('finish', cycles=n)


def trend(series, within=False):
    # Medians suppress single spikes. Compare both late quarters to the
    # earlier baseline, above the variation observed in the first quarter.
    n = len(series)
    groups = [series[i*n//4:(i+1)*n//4] for i in range(4)]
    medians = list(map(statistics.median, groups))
    baseline = medians[0]
    mad = statistics.median(abs(v - baseline) for v in groups[0])
    margin = max(3 * mad, 0.01 * baseline if within else 0)
    return dict(quarter_median_bytes=medians, baseline_mad_bytes=mad, margin_bytes=margin,
                sustained=min(medians[2:]) > baseline + margin)


def audit(out):
    path = out / 'events.jsonl'
    rows = [json.loads(line) for line in path.read_text(encoding='utf-8').splitlines()]
    first = rows[0]
    smoke = first['smoke_cycles']
    idle = 1 if smoke else IDLE
    require(smoke is None or type(smoke) is int and smoke > 0, 'invalid smoke count')
    require(first['idle_seconds'] == idle and first['pairs'] == PAIRS, 'incorrect idle schedule')
    token = first['token']
    require(re.fullmatch('[a-f0-9]{16}', token), 'invalid run token')
    build = first['build']
    window = build.get('window', 'cpu')
    require(window in ('cpu', 'gpui'), 'invalid window backend')
    require(re.fullmatch('[0-9a-f]{40}', build['sha']) and int(build['sha'], 16), 'invalid commit')
    require(build['os'] in ('linux', 'windows', 'darwin') and build['arch'], 'unknown machine')
    require(first['metric'] == ('working set' if build['os'] == 'windows' else 'RSS'), 'wrong memory metric')
    for digest in [build['cli_sha256'], build['shell_sha256'], build['assets']['app.json']]:
        require(re.fullmatch('[0-9a-f]{64}', digest), 'invalid digest')
    started = datetime.fromisoformat(first['utc'])
    position = 0

    def read(event, **expected):
        nonlocal position
        require(position < len(rows), f'missing {event}')
        row = rows[position]
        previous = rows[position - 1]['seconds'] if position else 0
        position += 1
        require(row['event'] == event and all(row[k] == v for k, v in expected.items()),
                f'line {position}: expected {event} {expected}, got {row}')
        elapsed = row['seconds']
        wall = datetime.fromisoformat(row['utc'])
        require(wall.utcoffset().total_seconds() == 0 and abs((wall - started).total_seconds() - elapsed) < 2
                and 0 <= elapsed - previous <= 120, f'inconsistent timing at {position}')
        return row

    read('start')
    memory, counts = [], []
    while True:
        n = len(memory) + 1
        opened = read('open', cycle=n)
        final = opened['final']
        pid = opened['pid']
        require(type(pid) is int and pid > 0 and type(final) is bool, 'invalid launch')
        previous = note(token, n - 1)
        agent = read('loaded', value=previous)['agent']
        require('KrateNative/' in agent and 'QuickJS' in agent, 'wrong renderer')
        if not final:
            expected = note(token, n)
            before = read('save', value=expected, disk=expected)['seconds']
            samples = []
            for step in range(PAIRS):
                row = read('idle', step=step, review=expected, editor=expected)
                sizes = row['resident_bytes_by_pid']
                require(str(pid) in sizes and all(k.isdecimal() and type(v) is int and v > 0
                                                for k, v in sizes.items()), 'invalid process sample')
                require(row['processes'] == len(sizes) and row['total_bytes'] == sum(sizes.values()),
                        'inconsistent process counts or memory')
                require(idle <= row['idle_seconds'] <= idle + 2 and row['seconds'] - before >= row['idle_seconds'],
                        'incorrect idle interval')
                before = row['seconds']
                samples.append(row['total_bytes'])
                counts.append(len(sizes))
            memory.append(samples)
        stderr = out / f'{n:06d}.stderr'
        check_stderr(stderr, window)
        closed = read('close', code=0, reply='ok', survivors={}, crashes=[], disk=previous if final else expected,
                      stderr_sha256=desktop.digest(stderr))
        if final:
            break
        duration = closed['seconds'] - rows[1]['seconds']
    finish = read('finish', cycles=len(memory))
    require(memory and position == len(rows), 'empty or trailing evidence')
    if smoke:
        require(len(memory) == smoke, 'incomplete smoke')
    else:
        require(duration >= DURATION and len(memory) >= 30, 'incomplete two-hour run')
    results = dict(kind='smoke' if smoke else 'two-hour', sha=build['sha'], os=build['os'], arch=build['arch'],
                   start=first['utc'], finish=finish['utc'], loop_seconds=duration, cycles=len(memory),
                   reopens=len(memory), view_switches=len(counts)*2, idle_samples=len(counts),
                   peak_process_count=max(counts), metric=first['metric'], events_sha256=desktop.digest(path))
    if not smoke:
        cycle_medians = list(map(statistics.median, memory))
        step_medians = list(map(statistics.median, zip(*memory)))
        results.update(across_launches=trend(cycle_medians), within_launch=trend(step_medians, within=True),
                       cycle_median_bytes=cycle_medians, step_median_bytes=step_medians)
    return results


def verify(out, write=False, sha=None):
    result = audit(out)
    require(sha is None or sha == result['sha'], 'wrong candidate commit')
    summary = out / 'summary.json'
    if write:
        with summary.open('x', encoding='utf-8') as f:
            json.dump(result, f, indent=2, allow_nan=False)
            f.write('\n')
    else:
        require(result == json.loads(summary.read_text(encoding='utf-8')), 'summary mismatch')
        require(result['kind'] == 'two-hour', 'smoke cannot establish two-hour reliability')
    print(json.dumps(result, indent=2))
    if result['kind'] == 'two-hour':
        require(not result['across_launches']['sustained'] and not result['within_launch']['sustained'],
                'sustained memory growth requires investigation')


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('--window', choices=('cpu', 'gpui'))
    ap.add_argument('--bin', type=Path)
    ap.add_argument('--packages', type=Path, default=HERE.parent / 'packages')
    ap.add_argument('--out', type=Path)
    ap.add_argument('--sha')
    ap.add_argument('--cycles', type=int, help='short smoke only, never a two-hour pass')
    ap.add_argument('--verify', type=Path, help='audit a finished two-hour run')
    args = ap.parse_args()
    if args.verify:
        if args.window or args.bin or args.out or args.cycles is not None:
            ap.error('--verify accepts only --sha alongside it')
        return verify(args.verify, sha=args.sha)
    args.window = args.window or "cpu"
    if not args.bin or not args.out or not re.fullmatch('[0-9a-f]{40}', args.sha or '') or not int(args.sha, 16):
        ap.error('--bin, --out and a full, non-zero --sha are required')
    if args.cycles is not None and args.cycles < 1:
        ap.error('--cycles must be positive')

    def stop(*_):
        raise KeyboardInterrupt('termination requested')

    signal.signal(signal.SIGTERM, stop)
    args.bin = args.bin.resolve()
    run(args)
    verify(args.out, write=True)


if __name__ == '__main__':
    main()
