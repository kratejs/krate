#!/usr/bin/env python3
"""inline.py <dist> <out>: the scripts of each page in order, inline ones as files of their own."""
import hashlib, html, os, re, sys
dist, out = map(os.path.abspath, sys.argv[1:3]); os.makedirs(out, exist_ok=True)
roots, order = set(), {}
for d, _, fs in os.walk(dist):
    for f in fs:
        if not f.endswith('.html'): continue
        p = os.path.join(d, f); t = open(p).read(); now, later = [], []
        for m in re.finditer(r'<script([^>]*)>(.*?)</script', t, re.S):
            at, body = m[1], m[2]
            ty = re.search(r'type="([^"]*)"', at); ty = ty[1] if ty else ''
            if ty not in ('', 'module', 'text/javascript'): continue
            src = re.search(r'\bsrc="([^"]*)"', at)
            if src:
                u = src[1].split('?')[0]
                if '//' in u or not os.path.exists(dist + '/' + u.lstrip('/')): continue
                u = u.lstrip('/')
            elif body.strip():
                h = os.path.basename(out).replace('-', '_') + '_' + hashlib.sha1(body.encode()).hexdigest()[:10] + '.js'
                open(f'{out}/{h}', 'w').write(body); u = f'{out}/{h}'
            else: continue
            (later if ty == 'module' or 'defer' in at else now).append('/' + u); roots.add(u)
        order[os.path.relpath(p, dist)] = now + later
open(out + '/roots.txt', 'w').write('\n'.join(sorted(roots)))
open(out + '/order.txt', 'w').write('\n'.join(p + ' ' + ' '.join(v) for p, v in sorted(order.items())))
print(len(roots), 'scripts')
