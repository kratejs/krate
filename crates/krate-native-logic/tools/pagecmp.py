#!/usr/bin/env python3
"""pagecmp.py <runner> <dist> [filter]: pages with compiled scripts against the same on QuickJS."""
import collections, concurrent.futures as cf, json, os, re, subprocess, sys
S = os.environ['TRIAL']; run, dist = sys.argv[1:3]
order = S + ('/inline-ex' if 'ex-' in run else '/inline-docs') + '/order.txt'
pages = sorted(os.path.relpath(os.path.join(d, f), dist) for d, _, fs in os.walk(dist) for f in fs if f.endswith('.html'))
pages = [p for p in pages if len(sys.argv) < 4 or re.search(sys.argv[3], p)]
def one(p):
    out = f"{S}/tmp/{os.path.basename(run)}-{p.replace('/', '_')}"
    try: a = subprocess.run([run, dist, p, out, order], capture_output=True, text=True, timeout=120)
    except subprocess.TimeoutExpired: return p, 'hangs', '', ''
    if a.returncode: return p, f'stops ({a.returncode})', a.stderr[-300:], ''
    q = subprocess.run([S + '/bin/headless', '--root', dist, '--page', p, '--viewport', '1280x800'], input='idle 1500\nhtml\nconsole\n', capture_output=True, text=True)
    lines = q.stdout.split('\n')
    try: want = json.loads(lines[1][3:])
    except Exception: return p, 'QuickJS run failed', q.stderr[-200:], ''
    got = open(out).read(); os.remove(out)
    norm = lambda h: re.sub(r'\s+', ' ', h)
    same = norm(got) == norm(want)
    i = next((i for i, (x, y) in enumerate(zip(got, want)) if x != y), 0)
    return p, 'same' if same else 'differs', a.stdout.strip(), '' if same else f'    got  {got[max(0,i-60):i+90]!r}\n    want {want[max(0,i-60):i+90]!r}'
with cf.ThreadPoolExecutor(4) as ex: rows = list(ex.map(one, pages))
c = collections.Counter(r[1] for r in rows); clean = sum(r[1] == 'same' and not r[2] for r in rows)
print(len(rows), 'pages:', dict(c), f'{clean} of them without anything logged')
errs = collections.Counter(re.sub(r'^[^:]*: ', '', l) for r in rows for l in r[2].split('\n') if l)
for e, n in errs.most_common(40): print(f'{n:4} {e[:170]}')
seen = set()
for r in rows:
    if r[1] != 'same': 
        k = r[3][:90]
        if k not in seen and len(seen) < 14: seen.add(k); print(r[0], r[1]); print(r[3])
