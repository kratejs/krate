#!/usr/bin/env python3
"""mounts.py <compiled binary>: memory after mounting and unmounting."""
import os, subprocess, sys
S = os.environ['TRIAL']; B = os.environ['BENCH_DIST']
cmds = 'rest 100\nmounts menu 100\nrest 50\ngc\nheap\n' + 'mounts menu 1000\nrest 50\ngc\nheap\n' * 3 + 'mounts rows 3\nrest 50\ngc\nheap\n' + 'mounts rows 10\nrest 50\ngc\nheap\n' * 3 + 'console\n'
r = subprocess.run([sys.argv[1], B, 'work/index.html'], input=cmds, capture_output=True, text=True)
print(r.stdout, r.stderr)
src = ' '.join(l for l in open(S + '/mounts.js').read().split('\n') if not l.startswith('//'))
cmds = ['idle 3000', 'eval ' + src, 'eval krateMounts.menu(100)', 'gc', 'heap'] + ['eval krateMounts.menu(1000)', 'gc', 'heap'] * 3 + ['eval krateMounts.rows(3)', 'gc', 'heap'] + ['eval krateMounts.rows(10)', 'gc', 'heap'] * 3
r = subprocess.run([S + '/bin/headless', '--root', B, '--page', 'work/index.html', '--viewport', '1280x800'], input='\n'.join(cmds) + '\n', capture_output=True, text=True)
print('QuickJS\n' + '\n'.join(l for l in r.stdout.split('\n') if 'malloc' in l or 'err' in l), r.stderr)
