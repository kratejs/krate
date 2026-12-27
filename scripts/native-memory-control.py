"""Compare longer single-process Linux note sessions. No release qualification."""
from importlib.util import module_from_spec, spec_from_file_location
from pathlib import Path
from types import SimpleNamespace
import json
import os
import secrets
import subprocess
import sys
import tempfile

spec = spec_from_file_location("reliability", Path(__file__).with_name("native-reliability.py"))
r = module_from_spec(spec)
spec.loader.exec_module(r)


def counters(pid):
    base = Path('/proc') / str(pid)
    fields = {'Rss', 'Pss_File', 'Pss_Shmem', 'Anonymous', 'Private_Dirty', 'Private_Clean', 'Swap', 'Threads'}
    values = {'fds': len(list((base / 'fd').iterdir()))}
    for name in ('smaps_rollup', 'status'):
        for line in (base / name).read_text().splitlines():
            key, _, raw = line.partition(':')
            if key in fields:
                values[key] = int(raw.split()[0]) * (1024 if 'kB' in raw else 1)
    return values


def run(mode, out):
    r.require(mode in ('stock', 'quiet', 'replace', 'serial', 'allocator'), mode)
    args = SimpleNamespace(bin=Path('candidate/core-linux-x64/bin').resolve(),
                           packages=Path('release-src/packages').resolve(), sha=os.environ['CANDIDATE_SHA'])
    with tempfile.TemporaryDirectory() as folder:
        root = Path(folder)
        app, shell, build = r.build(root, args)
        home = root / 'home'
        home.mkdir(mode=0o700)
        text = r.note(secrets.token_hex(8), 1)
        path = home / r.APP / 'note.txt'
        env = r.environment(home)
        env['KRATE_FRAME_LOG'] = str(root / 'frames')
        if mode == 'serial':
            env['KRATE_RENDER_THREADS'] = '1'
        if mode == 'allocator':
            env.update(MALLOC_ARENA_MAX='1', MALLOC_TRIM_THRESHOLD_='0')
        err = out.with_suffix('.stderr')
        with out.open('x') as f, err.open('xb') as stderr, subprocess.Popen(
                [shell, '--dev', app], cwd=home, env=env, start_new_session=True, stdin=subprocess.PIPE,
                stdout=subprocess.PIPE, stderr=stderr, encoding='utf-8', bufsize=1) as proc:
            log = r.Log(f)
            log('start', mode=mode, build=build, pid=proc.pid)
            try:
                s = r.desktop.Shell(proc, None)
                r.require(s.line() == 'ready' and r.loaded(s) == '', 'initial load')
                r.require(r.edit(s, text) == path.read_text(), 'initial save')
                if mode == 'replace':
                    r.require(s.query("(() => { const h=history; h.pushState=h.replaceState.bind(h); return true; })()"), 'replace setup')
                offset = 0
                for step in range(108):
                    if mode != 'quiet':
                        s.query("(document.getElementById('review').click(), true)")
                        note = r.state(s, '/review', "document.getElementById('saved')?.textContent",
                                       "document.getElementById('saved').textContent")
                        r.require(note == text, 'review')
                        s.query("(document.getElementById('edit').click(), true)")
                        r.require(r.loaded(s) == text, 'editor')
                    count = s.query("history.length")
                    seconds = r.wait_idle(proc, 12)
                    current = counters(proc.pid)
                    frames, offset, _ = r.desktop.read_frames(root / 'frames', offset)
                    r.require(seconds >= 12 and path.read_text() == text, 'idle or save')
                    log('idle', step=step+1, idle_seconds=seconds, history=count, **current,
                        frames=len(frames), rasters=sum(v['rasters'] for v in frames))
                    if (step + 1) % 10 == 0:
                        print(mode, step + 1, current['Rss'], current['Anonymous'], count, flush=True)
                r.require(proc.poll() is None and path.read_text() == text, 'end state')
                proc.stdin.write('quit\n')
                proc.stdin.flush()
                r.require(s.line() == 'ok' and proc.wait(timeout=60) == 0, 'exit')
                r.require(not r.members(proc.pid, set(), r.snapshot(0)), 'survivor')
                r.require(path.read_text() == text, 'post-exit read')
                r.check_stderr(err)
                log('finish', exit=proc.returncode, saved=True, stderr_sha256=r.desktop.digest(err))
            finally:
                if proc.poll() is None:
                    proc.kill()


if __name__ == '__main__':
    run(sys.argv[1], Path(sys.argv[2]))
