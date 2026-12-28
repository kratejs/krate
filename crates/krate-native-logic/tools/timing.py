#!/usr/bin/env python3
"""Sizes and cargo times of page logic as a library, compiled here and not from a cache."""
import glob, os, resource, subprocess, sys, time
S = os.environ['TRIAL']; T = os.environ['CARGO_TARGET_DIR']
env = {**os.environ, 'CARGO_BUILD_JOBS': '8'}; env.pop('RUSTC_WRAPPER', None)
def run(*a):
    r0 = resource.getrusage(resource.RUSAGE_CHILDREN); t = time.time()
    r = subprocess.run(a, env=env, capture_output=True, text=True)
    if r.returncode: print(r.stderr[-1500:]); 
    r1 = resource.getrusage(resource.RUSAGE_CHILDREN)
    return f'{time.time() - t:.1f} s (processor {r1.ru_utime + r1.ru_stime - r0.ru_utime - r0.ru_stime:.1f} s)'
for prof in sys.argv[1].split(','):
    for g in sys.argv[2].split(','):
        os.chdir(f'{S}/gen-lib-{g}'); mods = sorted(glob.glob('js_*'))
        pk = [x for m in mods + ['krate-js-rt', f'{g}_logic'] for x in ('-p', m)]
        subprocess.run(['cargo', 'clean', '--profile', prof, *pk], env=env, capture_output=True)
        clean = run('cargo', 'build', '--profile', prof, '-p', f'{g}_logic')
        so = f'{T}/{prof}/lib{g}_logic.so'; size = os.path.getsize(so)
        edit = '-'
        page = [m for m in mods if m.startswith(('js_work', 'js_krate_docs', 'js_index'))]
        if page:
            open(f'{page[0]}/lib.rs', 'a').write(f'// edited {time.time()}\n'); edit = run('cargo', 'build', '--profile', prof, '-p', f'{g}_logic')
        print(f'{prof} {g}: clean {clean}, one page edited {edit}, {size} bytes; load {os.getloadavg()[0]:.0f}', flush=True)
