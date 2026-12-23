#!/usr/bin/env python3
"""prof.py <binary with symbols> <op> <times>: where the time of one operation goes."""
import collections, os, re, subprocess, sys
sys.path.insert(0, os.environ['BENCH_TOOLS'])
from samples import Symbols
S = os.environ['TRIAL']; B = os.environ['BENCH_DIST']
binary, op, times = sys.argv[1:4]
out = S + '/tmp/samples'
cmds = f'measure {op} 3\nsignal USR1\nmeasure {op} {times}\nsignal USR2\n'
subprocess.run([binary, B, 'work/index.html'], input=cmds, text=True, capture_output=True, env={**os.environ, 'LD_PRELOAD': S + '/bin/sampler.so', 'KRATE_SAMPLES': out})
sym = Symbols(binary)
lines = open(out).read().split('\n'); cut = lines.index('maps')
exe = os.path.realpath(binary)
maps = [(int(a, 16), int(b, 16), int(o, 16), f) for l in lines[cut+1:] if (m := re.match(r'(\w+)-(\w+) \S+ (\w+) \S+ \S+\s+(\S*)', l)) for a, b, o, f in [m.groups()]]
def name(addr):
    for a, b, o, f in maps:
        if a <= addr < b:
            if f == exe:
                off = addr - a + o
                try: return sym.name(off)
                except Exception: return '?'
            return os.path.basename(f)
    return '?'
cache = {}
callers = {k: collections.Counter() for k in sys.argv[4:]}
own, total, n = collections.Counter(), collections.Counter(), 0
for l in lines[:cut]:
    st = l.split('|')[0].split()[2:]
    names = []
    for i, a in enumerate(st):
        a = int(a, 16) - (1 if i > 2 else 0)
        if a not in cache: cache[a] = name(a) or '?'
        names.append(cache[a])
    names = [x for x in names if 'sampler' not in x and x != '?'][0:]
    if not names: continue
    if names[0].startswith('libc'): names.pop(0)
    if not any('f31_body' in x for x in names) or any('Vm>::collect' in x for x in names): continue
    n += 1
    own[names[0]] += 1
    for k, c in callers.items():
        for i, x in enumerate(names):
            if k in x:
                up = [y for y in names[i+1:] if k not in y][:3]
                c[' < '.join(re.sub(r'krate_js_rt::|js_krate_client_C_p7_Brz::|core::ops::function::|<rt::Ctx>::', '', y)[:46] for y in up)] += 1
                break
    for x in set(names): total[x] += 1
print(n, 'samples'); 
short = lambda x: re.sub(r'krate_js_rt::', '', x)[:100]
print('own'); [print(f'{100*c/n:5.1f}% {short(k)}') for k, c in own.most_common(38)]
print('with callees'); [print(f'{100*c/n:5.1f}% {short(k)}') for k, c in total.most_common(60)]

for k, c in callers.items():
    print('callers of', k)
    for x, m in c.most_common(22): print(f'{100*m/n:5.1f}% {x}')
