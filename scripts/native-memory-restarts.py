"""Eight short Linux launches per shell with the release loop's normal idle interval.

These traces are separate from qualification and have no pass status.
"""
from importlib.util import module_from_spec, spec_from_file_location
from pathlib import Path
from types import SimpleNamespace
import os
import secrets
from statistics import median
import sys
import tempfile

spec = spec_from_file_location("reliability", Path(__file__).with_name("native-reliability.py"))
r = module_from_spec(spec)
spec.loader.exec_module(r)


def compare(kind):
    r.require(kind in ('original', 'experimental'), 'unknown shell')
    original = kind == 'original'
    location = 'candidate/core-linux-x64/bin' if original else 'experimental'
    args = SimpleNamespace(bin=Path(location).resolve(), packages=Path('release-src/packages').resolve(),
                           sha=os.environ['CANDIDATE_SHA' if original else 'GITHUB_SHA'])
    out = Path('evidence') / kind
    out.mkdir()
    cycles = 8
    token = secrets.token_hex(8)
    with tempfile.TemporaryDirectory() as tmp, (out / 'restarts.jsonl').open('x') as dest:
        app, shell, build = r.build(Path(tmp), args)
        home = Path(tmp) / 'home'
        home.mkdir(mode=0o700)
        record = r.Log(dest)
        record('start', kind='restart-diagnostic', token=token, build=build, idle_seconds=r.IDLE,
               pairs=r.PAIRS, cycles=cycles, metric='RSS')
        data = []

        def observe(event, **kwargs):
            record(event, **kwargs)
            if event == 'idle':
                data[-1].append(kwargs['total_bytes'])

        for step in range(1, cycles + 1):
            data.append([])
            r.session(shell, app, home, out, observe, step, token, r.IDLE)
            r.require(len(data[-1]) == r.PAIRS, 'missing idle observation')
            print(kind, step, data[-1], flush=True)
        r.session(shell, app, home, out, observe, cycles + 1, token, r.IDLE, final=True)
        positions = [median(row) for row in zip(*data)]
        record('finish', cycles=cycles, step_median_bytes=positions, within_launch=r.trend(positions, within=True))


if __name__ == '__main__':
    compare(sys.argv[1])
