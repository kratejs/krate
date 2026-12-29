// "JS loaded by the page": the JavaScript a visitor downloads on first load.
//
// The built page is served locally (static files, or the framework's own
// production server) and loaded cold in headless Chromium with the cache
// disabled. Every JavaScript response the page requests is recorded, and its
// body is gzipped at level 9 so the figure is comparable with the "emitted
// client JS" column. Scripts the page never requests (other routes, lazily
// loaded chunks, server bundles) are not counted. The counter is clicked after
// the measurement, only to prove the page really hydrated.
import http from 'node:http';
import { createRequire } from 'node:module';
import { readFile, stat } from 'node:fs/promises';
import { extname, join, normalize, sep } from 'node:path';
import { gzipSync } from 'node:zlib';
import { freePort, spawnProcess, waitForUrl } from './exec.mjs';

const require = createRequire(import.meta.url);

const MIME = {
  '.html': 'text/html; charset=utf-8',
  '.js': 'text/javascript; charset=utf-8',
  '.mjs': 'text/javascript; charset=utf-8',
  '.css': 'text/css; charset=utf-8',
  '.json': 'application/json',
  '.svg': 'image/svg+xml',
  '.ico': 'image/x-icon',
  '.woff2': 'font/woff2',
  '.txt': 'text/plain; charset=utf-8',
};

// serveStatic serves dir on a free port: "/" and directories map to
// index.html, and "/x" falls back to "/x.html".
async function serveStatic(dir) {
  const root = normalize(dir);
  const server = http.createServer(async (req, res) => {
    const urlPath = decodeURIComponent(new URL(req.url, 'http://x').pathname);
    const base = normalize(join(root, urlPath));
    if (base !== root && !base.startsWith(root + sep)) {
      res.writeHead(403).end();
      return;
    }
    for (const file of [base, join(base, 'index.html'), `${base}.html`]) {
      try {
        if (!(await stat(file)).isFile()) continue;
        const body = await readFile(file);
        res.writeHead(200, { 'content-type': MIME[extname(file)] ?? 'application/octet-stream' });
        res.end(body);
        return;
      } catch {
        // try the next candidate
      }
    }
    res.writeHead(404).end('not found');
  });
  const port = await freePort();
  await new Promise((resolve) => server.listen(port, '127.0.0.1', resolve));
  return { port, stop: () => new Promise((resolve) => server.close(() => resolve())) };
}

export async function startTarget(serve, workDir) {
  if (serve.static) return serveStatic(join(workDir, serve.static));
  const port = await freePort();
  const s = serve.command(port);
  const handle = spawnProcess(s.cmd, s.args, {
    cwd: workDir,
    env: { ...process.env, PORT: String(port) },
  });
  if (!(await waitForUrl(`http://127.0.0.1:${port}/`))) {
    await handle.stop();
    throw new Error('server did not become ready');
  }
  return { port, stop: () => handle.stop() };
}

function median(values) {
  const s = [...values].sort((a, b) => a - b);
  const mid = s.length >> 1;
  return s.length % 2 ? s[mid] : Math.round((s[mid - 1] + s[mid]) / 2);
}

async function loadOnce(browser, url) {
  const context = await browser.newContext();
  try {
    const page = await context.newPage();
    const scripts = new Map();
    const pending = [];
    page.on('response', (res) => {
      const type = res.request().resourceType();
      const ct = res.headers()['content-type'] ?? '';
      const isJs = type === 'script' || /javascript/.test(ct) || /\.m?js(\?|$)/.test(res.url());
      if (!isJs || res.status() >= 400) return;
      pending.push(
        res
          .body()
          .then((b) => scripts.set(res.url(), { raw: b.length, gzip: gzipSync(b, { level: 9 }).length }))
          .catch(() => {}),
      );
    });
    await page.goto(url, { waitUntil: 'networkidle' });
    await page.waitForTimeout(500);
    await Promise.all(pending);
    let raw = 0;
    let gzip = 0;
    for (const s of scripts.values()) {
      raw += s.raw;
      gzip += s.gzip;
    }
    // Not counted: only proves the page hydrated and the counter works.
    let hydrated = false;
    try {
      await page.click('button', { timeout: 3000 });
      await page.waitForFunction(() => document.body.textContent.includes('Count: 1'), null, { timeout: 3000 });
      hydrated = true;
    } catch {
      // reported below
    }
    return { requests: scripts.size, raw, gzip, hydrated };
  } finally {
    await context.close();
  }
}

/**
 * measurePageJs serves a built fixture and returns the median JavaScript
 * downloaded by the page "/" on a cold load: { requests, rawBytes, gzipBytes,
 * hydrated }. serve is { static: <dir relative to workDir> } or
 * { command: (port) => ({ cmd, args }) } for a framework's own server. Returns
 * null with a reason in `error` when Playwright or its browser is missing.
 */
export async function measurePageJs(serve, workDir, { runs = 3 } = {}) {
  let chromium;
  try {
    ({ chromium } = require('playwright'));
  } catch {
    return { error: 'playwright is not installed (run pnpm install at the repo root)' };
  }
  let browser;
  let target;
  try {
    browser = await chromium.launch();
    target = await startTarget(serve, workDir);
    const url = `http://127.0.0.1:${target.port}/`;
    await loadOnce(browser, url); // warm-up, discarded
    const samples = [];
    for (let i = 0; i < runs; i++) samples.push(await loadOnce(browser, url));
    return {
      requests: samples[0].requests,
      rawBytes: median(samples.map((s) => s.raw)),
      gzipBytes: median(samples.map((s) => s.gzip)),
      hydrated: samples.every((s) => s.hydrated),
    };
  } catch (err) {
    return { error: String(err.message ?? err).split('\n')[0] };
  } finally {
    if (target) await target.stop();
    if (browser) await browser.close();
  }
}
