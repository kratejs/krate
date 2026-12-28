import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { test } from 'node:test';
import { capturePage, launch, serve } from './capture.mjs';

test('only existing local script preloads can be set aside in a script-free capture', async (t) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'boxdiff-preloads-'));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  fs.writeFileSync(path.join(root, 'ok.js'), 'throw new Error("unexpected script execution")');
  fs.writeFileSync(path.join(root, 'index.html'), `<!doctype html>
    <link rel="preload" as="script" href="ok.js?v=1">
    <link rel="preload" as="script" href="absent.js">
    <link rel="stylesheet" href="missing.css">
    <p>Static content</p>`);
  const { server, port } = await serve(root);
  t.after(() => server.close());
  const browser = await launch();
  t.after(() => browser.close());
  const origin = 'http://127.0.0.1:' + port;
  const data = await capturePage(browser, origin, {
    root, page: 'index.html', viewport: { width: 400, height: 300 },
  });
  assert.deepEqual(data.blocked_script_preloads, [origin + '/ok.js?v=1']);
  assert.ok(data.failed_requests.some((url) => url.endsWith('/absent.js')));
  assert.ok(data.failed_requests.includes('404 ' + origin + '/missing.css'));
  assert.ok(!data.failed_requests.some((url) => url.includes('ok.js')));
});
