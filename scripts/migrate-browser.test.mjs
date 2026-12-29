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
  assert.deepEqual(JSON.parse(Buffer.concat(output).toString()), [
    [], ['startup failed'], ['Island failed to load'], ['Island failed to load'],
    ['hydration mismatch'], [], [],
  ]);
});
