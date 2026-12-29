// After the framework run, reuse its production builds for a mobile cold load.
import { readFileSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { pkgRoot, run } from './lib/exec.mjs';
import { BUILD_FRAMEWORKS, exeName } from './lib/frameworks.mjs';
import { startTarget } from './lib/pagejs.mjs';

const results = join(pkgRoot, 'results');
const data = JSON.parse(readFileSync(join(results, 'latest.json'), 'utf8'));
const config = join(results, 'counter-config.json');
const bin = process.env.KRATE_BIN || resolve(pkgRoot, '../..', process.env.CARGO_TARGET_DIR || 'target', 'release', exeName('krate-rs'));
const handles = [];
try {
  const targets = {};
  for (const id of ['krate', 'nextjs']) {
    const fixture = BUILD_FRAMEWORKS.find(f => f.id === id);
    const serve = id === 'krate' ? {
      command: port => ({ cmd: bin, args: ['serve', '--no-build', '--host', '127.0.0.1', '--port', String(port)] }),
    } : fixture.serve;
    const handle = await startTarget(serve, join(pkgRoot, 'fixtures', fixture.fixture));
    handles.push(handle);
    targets[id] = 'http://127.0.0.1:' + handle.port;
    const page = await fetch(targets[id]);
    if (!page.ok || !(await page.text()).includes('Count:')) throw new Error('Expected a counter page for ' + id);
  }
  const { profiles } = JSON.parse(readFileSync(join(pkgRoot, 'pageload.example.json'), 'utf8'));
  writeFileSync(config, JSON.stringify({
    krate: data.meta.commit,
    profiles: profiles.filter(p => p.id === 'lighthouse-mobile'),
    apps: [{ id: 'counter', name: 'Counter', pages: ['/'], targets }],
  }));
  const result = await run(process.execPath, [join(pkgRoot, 'src/pageload.mjs'), '--config', config, '--out', join(results, 'counter-load.json'), '--runs', '5']);
  if (result.code !== 0) throw new Error(result.stderr);
  const file = join(results, 'counter-load.json');
  const output = JSON.parse(readFileSync(file, 'utf8'));
  output.next = data.build.find(f => f.id === 'nextjs').version;
  writeFileSync(file, JSON.stringify(output, null, 2) + '\n');
  console.log(result.stdout);
} finally {
  await Promise.all(handles.map(h => h.stop()));
}
