import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { createServer } from 'node:http';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';

// Run with node --test scripts/migrate-browser.test.mjs after installing Chromium.
test('browser migration probes distinguish HTTP success from startup failures', async t => {
  const fixtures = new Map([
    ['/empty', '<body></body>'],
    ['/throws', '<script>throw new Error("startup failed")</script>'],
    ['/island', '<krate-island data-krate-island-error></krate-island>'],
    ['/late', `<krate-island></krate-island><script>
      const host = document.querySelector('krate-island')
      host.__krateHandle = {ready: Promise.resolve().then(() => host.setAttribute('data-krate-island-error', ''))}
    </script>`],
    ['/hydration', '<script>console.error("hydration mismatch")</script>'],
    ['/store', '<script>localStorage.setItem("visit","1")</script>'],
    ['/fresh', '<script>if(localStorage.visit)throw new Error("shared state")</script>'],
  ]);
  const server = createServer((req, res) => {
    res.writeHead(200, { 'Content-Type': 'text/html' });
    res.end(fixtures.get(req.url) ?? '');
  });
  server.listen(0, '127.0.0.1');
  t.after(() => server.close());
  await once(server, 'listening');
  const origin = `http://127.0.0.1:${server.address().port}`;
  const script = fileURLToPath(new URL('../crates/krate-cli/src/migrate-browser.cjs', import.meta.url));
  const child = spawn(process.execPath, [script], { stdio: ['pipe', 'pipe', 'inherit'] });
  const done = once(child, 'close');
  child.stdin.end(JSON.stringify({ origin, routes: [...fixtures.keys()] }));
  const output = await child.stdout.toArray();
  assert.equal((await done)[0], 0);
  assert.deepEqual(JSON.parse(Buffer.concat(output).toString()).map(row => row.errors), [
    [], ['startup failed'], ['Island failed to load'], ['Island failed to load'],
    ['hydration mismatch'], [], [],
  ]);
});

test('migration comparison reports mobile overflow, original text and pixel drift', async t => {
  const { rmSync, existsSync } = await import('node:fs');
  const { dirname } = await import('node:path');
  async function serve(migrated) {
    const server = createServer((req, res) => {
      res.writeHead(200, { 'Content-Type': 'text/html' });
      if (req.url === '/taller' && migrated) return res.end('<style>body{height:1150px;margin:0}</style>Old');
      const changed = migrated && req.url === '/changed';
      res.end(changed ? '<style>@media(max-width:500px){body{width:600px;background:red}}</style>New' : 'Old');
    });
    server.listen(0, '127.0.0.1');
    t.after(() => server.close());
    await once(server, 'listening');
    return 'http://127.0.0.1:' + server.address().port;
  }
  const original = await serve(false);
  const origin = await serve(true);
  const child = spawn(process.execPath, [fileURLToPath(new URL('../crates/krate-cli/src/migrate-browser.cjs', import.meta.url))], {stdio:['pipe','pipe','inherit']});
  const done = once(child, 'close');
  child.stdin.end(JSON.stringify({ origin, original, responsive:true, routes:['/', '/changed', '/taller'] }));
  const buffer = await child.stdout.toArray();
  assert.equal((await done)[0], 0);
  const [same, different, taller] = JSON.parse(Buffer.concat(buffer).toString());
  assert.deepEqual(same.errors, []);
  assert.equal(same.views.length, 3);
  assert.ok(different.errors.some(e => e.includes('375px: Horizontal overflow')));
  assert.ok(different.errors.some(e => e.includes('Visible text differs')));
  assert.ok(different.views[0].changedPercent > 90);
  assert.equal(different.views[1].overflow, 0);
  assert.ok(taller.errors.some(e => e.includes('Page height differs')));
  assert.ok(taller.views.every(v => v.changedPercent > 0 && v.changedPercent < 50));
  const prefix = different.views[0].evidencePrefix;
  assert.ok(existsSync(prefix + '-original.png') && existsSync(prefix + '-migrated.png'));
  rmSync(dirname(prefix), {recursive:true});
});
