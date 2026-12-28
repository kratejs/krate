// The work of bench.py in Chromium, for reference: the same page script on the
// same app, which the webview shell serves on a loopback port.
//
//   node chromium.mjs <playwright> <krate-shell> <apps> <out> [runs] [times]
import { spawn } from 'node:child_process';
import { appendFileSync, readFileSync } from 'node:fs';
import { loadavg } from 'node:os';
import { createInterface } from 'node:readline';
import { pathToFileURL } from 'node:url';

const [playwright, shell, apps, out, runs = 7, times = 5] = process.argv.slice(2);
const { chromium } = (await import(pathToFileURL(playwright))).default;
const page_js = readFileSync(new URL('page.js', import.meta.url), 'utf8');
const wanted = { work: ['clicks', 'typing', 'nodes', 'rows', 'dialog'], docs: ['toggle', 'theme'] };

for (let round = 0; round < Number(runs); round++) {
  for (const [app, names] of Object.entries(wanted)) {
    const start = JSON.parse(readFileSync(`${apps}/${app}/app.json`, 'utf8')).window.path ?? '/';
    const server = spawn(shell, ['--browser', `${apps}/${app}`], { stdio: ['ignore', 'pipe', 'pipe'] });
    const url = await new Promise((found) => {
      for (const s of [server.stdout, server.stderr])
        createInterface({ input: s }).on('line', (l) => { const m = /http:\/\/\S+/.exec(l); if (m) found(m[0]); });
    });
    const load = loadavg()[0];
    const browser = await chromium.launch({ headless: false, args: ['--disable-gpu'] });
    try {
      const page = await browser.newPage({ viewport: { width: 1280, height: 800 } });
      await page.goto(url);
      await page.goto(new URL(start, url).href, { waitUntil: 'load' });
      await page.evaluate(page_js);
      await page.waitForTimeout(app === 'docs' ? 3000 : 1500);
      const result = {};
      for (const n of names) result[n] = await page.evaluate(([n, t]) => globalThis.krateBench.measure(n, t), [n, Number(times)]);
      appendFileSync(out, JSON.stringify({ suite: 'work', app, kind: 'chromium', round, scale: 1, load: [load, loadavg()[0]], result }) + '\n');
    } finally {
      await browser.close();
      server.kill();
    }
  }
}
