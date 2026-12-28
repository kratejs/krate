#!/usr/bin/env python3
"""compare.py <compiled binary>...: the bench page headless on QuickJS and on
compiled scripts, taking turns; medians of the runs, and the page after them."""
import json, os, statistics, subprocess, sys
S = os.environ['TRIAL']; B = os.environ['BENCH_DIST']
OPS = [('clicks', 5), ('rows', 5), ('typing', 5), ('nodes', 5), ('dialog', 5)]
def quick(rounds=1):
    page = open(S + '/page.js').read()
    cmds = ['idle 3000', 'eval ' + ' '.join(l for l in page.split('\n') if not l.strip().startswith('//'))]
    cmds += [f"eval krateBench.measure('{n}', {t})" for n, t in OPS] + ['html', 'console']
    r = subprocess.run([S + '/bin/headless', '--root', B, '--page', 'work/index.html', '--viewport', '1280x800'], input='\n'.join(cmds) + '\n', capture_output=True, text=True, env={**os.environ, **({'LD_PRELOAD': S + '/bin/cpuclock.so'} if os.environ.get('CPU') else {})})
    return r.stdout.split('\n'), 2
def comp(b, more={}):
    cmds = [f'measure {n} {t}' for n, t in OPS] + ['html', 'console']
    r = subprocess.run([b, B, 'work/index.html'], input='\n'.join(cmds) + '\n', capture_output=True, text=True, env={**os.environ, **more, **({'LD_PRELOAD': S + '/bin/cpuclock.so'} if os.environ.get('CPU') else {})})
    return r.stdout.split('\n'), 0
runs, html = {}, {}
engines = {'quickjs': quick} | {os.path.basename(b): (lambda b=b: comp(b)) for b in sys.argv[1:]}
if os.environ.get("BORDER_TOO"): engines["over the border"] = lambda: comp(sys.argv[-1], {"BORDER": "1"})
for i in range(int(os.environ.get("ROUNDS", 5))):
    for e, f in engines.items():
        lines, skip = f()
        for (n, _), l in zip(OPS, lines[skip:]):
            try: rows = json.loads(l[3:])
            except Exception: print(e, n, l[:200]); continue
            assert all(r['ok'] for r in rows), (e, n)
            runs.setdefault((n, e), []).extend(r['script'] for r in rows[1:])
            runs.setdefault((n + ' first', e), []).append(rows[0]['script'])
        html[e] = json.loads(lines[skip + len(OPS)][3:])
        extra = [l for l in lines[skip + len(OPS) + 1:] if l and l != 'ok []']
        if extra and i == 0: print(e, 'console', extra[:3])
names = [n for o, _ in OPS for n in (o, o + ' first')]
print('| script work, ms | ' + ' | '.join(engines) + ' |\n| --- |' + ' ---: |' * len(engines))
for n in names:
    print(f'| {n} | ' + ' | '.join(f"{statistics.median(runs[n, e]):.2f} [{min(runs[n, e]):.1f}, {max(runs[n, e]):.1f}]" for e in engines) + ' |')
q = html['quickjs']
for e in engines:
    print(e, 'page', 'the same' if html[e] == q else 'DIFFERENT', len(html[e]))
    if html[e] != q:
        i = next((i for i, (a, b) in enumerate(zip(html[e], q)) if a != b), min(len(q), len(html[e])))
        print(' got ', html[e][max(0, i - 80):i + 120]); print(' want', q[max(0, i - 80):i + 120])
