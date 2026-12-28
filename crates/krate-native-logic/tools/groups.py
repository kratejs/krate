#!/usr/bin/env python3
"""groups.py <binary> <op> <times> <generated crates>: time by the compiled function that asked for it."""
import collections, glob, re, subprocess, sys, os
S = os.environ['TRIAL']
src = {}
for f in glob.glob(sys.argv[4] + '/js_*/lib.rs'):
    m = f.split('/')[-2]
    for a, b in re.findall(r'^// (.*)\n(?:pub )?fn (f\d+)<', open(f).read(), re.M): src[m + '::' + b] = a
code = open(S + '/prof.py').read().split("print(n, 'samples')")[0]
code = code.replace("    n += 1\n", "    n += 1\n    inner = next((x for x in names if re.match(r'js_\\w+::f\\d+', x)), '-'); by[re.match(r'[^:]*(::f\\d+)?', inner)[0]] += 1\n    kind[next((k for k in ('blitz_dom','parley','krate_doc','style::','selectors') if any(k in x for x in names[:names.index(inner)] if inner != '-')), 'compiled code and runtime')] += 1\n", 1)
code = code.replace("own, total, n =", "by, kind = collections.Counter(), collections.Counter()\nown, total, n =", 1)
sys.argv = ['prof.py'] + sys.argv[1:4]
exec(code)
print(n, 'samples;', ', '.join(f'{k} {100*c/n:.0f}%' for k, c in kind.most_common()))
for k, c in by.most_common(45): print(f'{100*c/n:5.1f}% {k.split("_")[-1]:>14} {src.get(k, "")[:105]}')
