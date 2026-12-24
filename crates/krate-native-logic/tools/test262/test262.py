#!/usr/bin/env python3
"""test262 on compiled scripts and on QuickJS. The suite is not in the
repository: fetch it first, e.g.

  git clone --depth 1 --filter=blob:none --sparse https://github.com/tc39/test262.git
  git -C test262 sparse-checkout set harness test/language test/built-ins

Then, with the build commands under whatever limits the machine wants:

  test262.py pick <suite>            writes list.txt from the suite's commit
  test262.py build <suite> <work>    compiles the listed tests (cargo)
  test262.py run <suite> <work>      runs both and prints counts by area
  test262.py run <suite> <work> --update   and writes expected.tsv

list.txt is what is included, expected.tsv what fails on compiled scripts.
`run` exits 1 when a test fails that is not expected to, or passes that is.
"""
import collections, os, queue, re, resource, subprocess, sys, tempfile, threading, time

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.abspath(os.path.join(HERE, '../../../..'))
LIST = os.path.join(HERE, 'list.txt')
EXPECTED = os.path.join(HERE, 'expected.tsv')

# What bundled web code is made of. Left out: what pages cannot use here (eval,
# module code, which the bundler resolved, realms, threads) and proposals.
AREAS = {
    'language': ['arguments-object', 'asi', 'block-scope', 'computed-property-names', 'destructuring',
                 'expressions', 'function-code', 'identifier-resolution', 'literals', 'rest-parameters',
                 'statementList', 'statements', 'types'],
    'built-ins': ['Array', 'ArrayBuffer', 'ArrayIteratorPrototype', 'AsyncFromSyncIteratorPrototype',
                  'AsyncFunction', 'AsyncGeneratorPrototype', 'AsyncIteratorPrototype', 'BigInt', 'Boolean',
                  'DataView', 'Date', 'decodeURI', 'decodeURIComponent', 'encodeURI', 'encodeURIComponent',
                  'Error', 'FinalizationRegistry', 'Function', 'GeneratorPrototype', 'global', 'isFinite',
                  'isNaN', 'Iterator', 'JSON', 'Map', 'MapIteratorPrototype', 'Math', 'NativeErrors',
                  'Number', 'Object', 'parseFloat', 'parseInt', 'Promise', 'Proxy', 'Reflect', 'RegExp',
                  'RegExpStringIteratorPrototype', 'Set', 'SetIteratorPrototype', 'String',
                  'StringIteratorPrototype', 'Symbol', 'TypedArray', 'TypedArrayConstructors', 'WeakMap',
                  'WeakRef', 'WeakSet'],
}
PER_DIRECTORY = 6
NOT_FEATURES = {'Temporal', 'ShadowRealm', 'Atomics', 'SharedArrayBuffer', 'decorators', 'tail-call-optimization',
                'explicit-resource-management', 'import-defer', 'source-phase-imports', 'import-attributes',
                'cross-realm', 'IsHTMLDDA', 'resizable-arraybuffer', 'arraybuffer-transfer', 'Float16Array'}
NOT_SOURCE = re.compile(r'\$262|\beval\s*\(|\bFunction\s*\(|\bwith\s*\(|\bimport\s*\(')


def meta(source):
    m = re.search(r'/\*---(.*?)---\*/', source, re.S)
    text = m.group(1) if m else ''
    def listed(key):
        m = re.search(rf'^{key}:[ \t]*(\[.*?\])?[ \t]*\n((?:[ \t]+- .*\n)*)', text, re.M)
        if not m:
            return []
        if m.group(1):
            return [x.strip() for x in m.group(1)[1:-1].split(',') if x.strip()]
        return [x.strip()[2:] for x in m.group(2).splitlines()]
    negative = re.search(r'^negative:[ \t]*\n((?:[ \t]+.*\n)+)', text, re.M)
    negative = dict(re.findall(r'(phase|type):\s*(\S+)', negative.group(1))) if negative else None
    return listed('flags'), listed('features'), negative


def eligible(path):
    with open(path, encoding='utf-8', errors='replace') as f:
        source = f.read()
    flags, features, negative = meta(source)
    if {'noStrict', 'raw', 'module', 'CanBlockIsFalse', 'CanBlockIsTrue'} & set(flags):
        return False
    if negative and negative.get('phase') != 'runtime':
        return False
    if NOT_FEATURES & set(features) or NOT_SOURCE.search(source):
        return False
    return True


def pick(suite):
    out = []
    for top, names in AREAS.items():
        for name in names:
            for d, dirs, files in os.walk(os.path.join(suite, 'test', top, name)):
                dirs.sort()
                ok = [f for f in sorted(files) if f.endswith('.js') and '_FIXTURE' not in f
                      and eligible(os.path.join(d, f))]
                # Spread over the directory, the same every time.
                n = min(PER_DIRECTORY, len(ok))
                out += [os.path.relpath(os.path.join(d, ok[i * len(ok) // n]), os.path.join(suite, 'test'))
                        for i in range(n)]
    commit = subprocess.run(['git', '-C', suite, 'rev-parse', 'HEAD'], capture_output=True, text=True).stdout.strip()
    with open(LIST, 'w') as f:
        f.write(f'# test262 {commit}\n' + ''.join(p + '\n' for p in out))
    print(len(out), 'tests')


def tests():
    return [l for l in open(LIST).read().split('\n') if l and not l.startswith('#')]


def write(path, text):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    if not os.path.exists(path) or open(path).read() != text:
        open(path, 'w').write(text)


def build(suite, work):
    gen = os.path.join(work, 'gen')
    subprocess.run(['cargo', 'run', '-q', '-p', 'krate-native-logic', '--bin', 'test262', '--', suite, gen,
                    os.path.join(REPO, 'crates/krate-js-rt'), LIST], cwd=REPO, check=True)
    negative = []
    parse_errors = []
    for p in tests():
        _, _, n = meta(open(os.path.join(suite, 'test', p), errors='replace').read())
        if n and n.get("phase") == "parse" and n.get("type") == "SyntaxError":
            parse_errors.append(p + "\n")
        if n:
            negative.append(f"{p}\t{n['type']}\n")
    write(os.path.join(work, 'parse-errors.txt'), ''.join(parse_errors))
    write(os.path.join(work, 'negative.tsv'), ''.join(negative))
    qjs = os.path.join(work, 'qjs')
    write(os.path.join(qjs, 'Cargo.toml'), '[package]\nname = "qjs262"\nversion = "0.0.0"\nedition = "2024"\n'
          '[dependencies]\nrquickjs = { version = "=0.15.0", features = ["std"] }\n[workspace]\n')
    write(os.path.join(qjs, 'src/main.rs'), open(os.path.join(HERE, 'qjs.rs')).read())
    lock = os.path.join(REPO, 'Cargo.lock')
    for d in (gen, qjs):
        if not os.path.exists(os.path.join(d, 'Cargo.lock')):
            write(os.path.join(d, 'Cargo.lock'), open(lock).read())
    env = dict(os.environ, CARGO_TARGET_DIR=os.path.join(os.environ.get('CARGO_TARGET_DIR', work), 'apps/test262'))
    subprocess.run(['cargo', 'build', '-q', '--release'], cwd=qjs, env=env, check=True)
    broken = []
    while True:
        r = subprocess.run(['cargo', 'build', '-q', '--keep-going'], cwd=gen, env=env, capture_output=True, text=True)
        if r.returncode == 0:
            break
        # A test whose Rust does not compile is a fault of the compiler: it
        # is taken out and counted.
        bad = {(c, n) for c, n in re.findall(r'(b\d+)/src/t(\d+)\.rs', r.stderr)}
        if not bad:
            sys.exit(r.stderr[-4000:])
        for c, n in bad:
            lib = os.path.join(gen, c, 'src/lib.rs')
            text = open(lib).read()
            text = re.sub(rf'^mod t{n};\n', '', text, flags=re.M)
            text = re.sub(rf'^    \({n}, .*\n', '', text, flags=re.M)
            open(lib, 'w').write(text)
            broken.append(f'{tests()[int(n)]}\tdoes not compile as Rust\n')
        print(len(bad), 'tests do not compile as Rust', file=sys.stderr)
    write(os.path.join(work, 'broken.tsv'), ''.join(broken))


def bounded():
    # A test that allocates without end must not take the machine with it.
    resource.setrlimit(resource.RLIMIT_AS, (2 << 30, 2 << 30))


def watch_memory(p):
    # Darwin rejects the 2 GiB address-space limit. Sample resident KiB
    # instead. The per-test wall clock below still bounds a hung runner.
    while p.poll() is None:
        rss = subprocess.run(['ps', '-o', 'rss=', '-p', str(p.pid)], capture_output=True).stdout.strip()
        if rss.isdigit() and int(rss) > 2 << 20:
            p.kill()
            return
        try:
            p.wait(timeout=0.05)
        except subprocess.TimeoutExpired:
            pass


def drive(command, env):
    """Runs a runner from test to test, starting it again after one that ends
    the process or does not return."""
    results, first = {}, 0
    errors = tempfile.TemporaryFile()
    while True:
        p = subprocess.Popen(command(first), stdout=subprocess.PIPE, stderr=errors, env=env,
                             preexec_fn=None if sys.platform == 'darwin' else bounded)
        if sys.platform == 'darwin':
            threading.Thread(target=watch_memory, args=(p,), daemon=True).start()
        lines = queue.Queue()
        # Given, not captured: the reader of a killed runner outlives it.
        def read(out, to):
            for l in out:
                to.put(l.decode('utf-8', 'replace').rstrip('\n'))
            to.put(None)
        threading.Thread(target=read, args=(p.stdout, lines), daemon=True).start()
        current = None
        since = time.monotonic()
        while True:
            try:
                line = lines.get(timeout=max(0.1, since + 10 - time.monotonic()))
            except queue.Empty:
                p.kill()
                results[current] = 'no end'
                break
            if line is None:
                p.wait()
                if p.returncode == 3:
                    break
                if current is not None and current not in results:
                    results[current] = f'ended the process ({p.returncode})'
                elif p.returncode == 0:
                    return results
                break
            word, _, rest = line.partition(' ')
            n, _, why = rest.partition(' ')
            if word == 'run':
                current, since = int(n), time.monotonic()
            elif word in ('pass', 'fail'):
                results[int(n)] = None if word == 'pass' else why
        if current is None:
            errors.seek(0)
            sys.exit(f"the runner does not start ({command(first)[0]} {p.returncode}): " + errors.read().decode(errors="replace")[-2000:])
        first = current + 1


def area(path):
    return '/'.join(path.split('/')[:2])


def run(suite, work, update):
    names = tests()
    env = dict(os.environ, NEGATIVE=os.path.join(work, 'negative.tsv'))
    target = os.path.join(os.environ.get('CARGO_TARGET_DIR', work), 'apps/test262')
    compiled = drive(lambda n: [os.path.join(target, 'debug/run262'), str(n)], env)
    quick = drive(lambda n: [os.path.join(target, 'release/qjs262'), suite, LIST, str(n)], env)
    missing = {}
    for f in ('gen/skipped.tsv', 'broken.tsv'):
        for l in open(os.path.join(work, f)).read().splitlines():
            path, _, why = l.partition('\t')
            missing[path] = why
    # The pinned sample includes negative syntax cases. Only a parser
    # rejection satisfies them, never a Rust build error or runtime throw.
    parse_errors = set(open(os.path.join(work, 'parse-errors.txt')).read().splitlines())
    failed, counts = {}, collections.defaultdict(lambda: [0, 0, 0, 0])
    for n, path in enumerate(names):
        why = missing.get(path, compiled.get(n, 'not run'))
        if path in parse_errors:
            rejected = missing.get(path, '').startswith('does not parse: ')
            why = None if rejected else why or 'expected a parse-time SyntaxError'
        c = counts[area(path)]
        c[0] += 1
        c[1] += why is None
        c[2] += quick.get(n, '') is None
        c[3] += why is None or quick.get(n, '') is not None
        if why is not None:
            failed[path] = (why, quick.get(n, '') is None)
    write(os.path.join(work, 'failed.tsv'),
          ''.join(f"{p}\t{'quickjs passes' if q else 'quickjs fails'}\t{w}\n" for p, (w, q) in failed.items()))
    print('| area | tests | compiled | QuickJS |\n| --- | ---: | ---: | ---: |')
    total = [0, 0, 0, 0]
    for a, c in sorted(counts.items()):
        total = [x + y for x, y in zip(total, c)]
        print(f'| {a} | {c[0]} | {c[1]} | {c[2]} |')
    print(f'| all | {total[0]} | {total[1]} | {total[2]} |')
    expected = {}
    if os.path.exists(EXPECTED):
        expected = dict(l.split('\t', 1) for l in open(EXPECTED).read().splitlines() if '\t' in l)
    if update:
        write(EXPECTED, ''.join(f'{p}\t{w[:100]}\n' for p, (w, _) in sorted(failed.items())))
        return
    new = sorted(set(failed) - set(expected))
    fixed = sorted(set(expected) - set(failed))
    for p in new:
        print('FAILS', p, failed[p][0])
    for p in fixed:
        print('PASSES, but is listed as failing', p)
    sys.exit(1 if new or fixed else 0)


if __name__ == '__main__':
    match sys.argv[1:]:
        case ['pick', suite]:
            pick(os.path.abspath(suite))
        case ['build', suite, work]:
            build(os.path.abspath(suite), os.path.abspath(work))
        case ['run', suite, work, *more]:
            run(os.path.abspath(suite), os.path.abspath(work), '--update' in more)
        case _:
            sys.exit(__doc__)
