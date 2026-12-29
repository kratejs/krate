#!/usr/bin/env node
// Page-load comparison for an app before and after `krate migrate nextjs`.
//
//   node src/pageload.mjs --config pageload.config.json [--out results/pageload.json]
//                         [--runs N] [--app <id>] [--profile <id>]
//
// The config names running servers, so this script never builds or starts an
// app. Each page is loaded cold in headless Chromium with the network and CPU
// throttled through the DevTools protocol, and the median of N runs is kept.
// Time to first byte is not reported: DevTools applies its latency after the
// response headers arrive, so the browser's own timing does not include it.
// See the README section "Page load on migrated apps" for the config format.
import os from 'node:os';
import { createRequire } from 'node:module';
import { readFileSync, writeFileSync, mkdirSync } from 'node:fs';
import { dirname, resolve } from 'node:path';

const require = createRequire(import.meta.url);

function parseArgs(argv) {
  const opts = { config: null, out: 'results/pageload.json', runs: 5, app: null, profile: null };
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a === '--config') opts.config = argv[++i];
    else if (a === '--out') opts.out = argv[++i];
    else if (a === '--runs') opts.runs = Number(argv[++i]);
    else if (a === '--app') opts.app = argv[++i];
    else if (a === '--profile') opts.profile = argv[++i];
    else throw new Error(`unknown argument ${a}`);
  }
  if (!opts.config) throw new Error('--config <file> is required');
  if (!Number.isInteger(opts.runs) || opts.runs < 1) throw new Error('--runs must be a positive integer');
  return opts;
}

function median(values) {
  const v = values.filter((x) => typeof x === 'number' && Number.isFinite(x)).sort((a, b) => a - b);
  if (v.length === 0) return null;
  const mid = v.length >> 1;
  return v.length % 2 ? v[mid] : (v[mid - 1] + v[mid]) / 2;
}

// Runs in the page before any of its scripts. Buffered observers keep the
// entries that fire before we read them.
function collectInPage() {
  const m = { lcp: null, fcp: null, longTasks: [] };
  window.__pageload = m;
  const observe = (type, cb) => {
    try {
      new PerformanceObserver((list) => list.getEntries().forEach(cb)).observe({ type, buffered: true });
    } catch {
      // The entry type is not supported; the metric stays null.
    }
  };
  observe('largest-contentful-paint', (e) => {
    m.lcp = e.startTime;
  });
  observe('paint', (e) => {
    if (e.name === 'first-contentful-paint') m.fcp = e.startTime;
  });
  observe('longtask', (e) => {
    m.longTasks.push([e.startTime, e.duration]);
  });
}

const KIND = { Document: 'html', Script: 'js', Stylesheet: 'css', Image: 'image', Font: 'font' };

// A target is a base URL, or { url, cookie } to send a Cookie header with
// every request (a signed-in session, for pages behind a login).
function targetOf(spec) {
  return typeof spec === 'string' ? { url: spec, cookie: null } : { url: spec.url, cookie: spec.cookie ?? null };
}

async function loadOnce(browser, url, profile, cookie) {
  const context = await browser.newContext({
    extraHTTPHeaders: cookie ? { cookie } : undefined,
    viewport: { width: 412, height: 823 },
    deviceScaleFactor: 1.75,
    isMobile: true,
    hasTouch: true,
  });
  const page = await context.newPage();
  const cdp = await context.newCDPSession(page);
  await cdp.send('Network.enable');
  await cdp.send('Network.setCacheDisabled', { cacheDisabled: true });
  await cdp.send('Network.emulateNetworkConditions', {
    offline: false,
    latency: profile.rttMs,
    downloadThroughput: (profile.downKbps * 1000) / 8,
    uploadThroughput: (profile.upKbps * 1000) / 8,
  });
  await cdp.send('Emulation.setCPUThrottlingRate', { rate: profile.cpuSlowdown });
  await page.addInitScript(collectInPage);

  const requests = new Map();
  let start = null;
  let lastFinish = null;
  let inflight = 0;
  let lastActivity = Date.now();
  cdp.on('Network.requestWillBeSent', (e) => {
    if (e.request.url.startsWith('data:')) return;
    if (start === null) start = e.timestamp;
    if (!requests.has(e.requestId)) inflight++;
    requests.set(e.requestId, { type: e.type, bytes: 0, done: false });
    lastActivity = Date.now();
  });
  const finish = (e, bytes) => {
    const r = requests.get(e.requestId);
    if (!r || r.done) return;
    r.done = true;
    r.bytes = bytes;
    inflight--;
    lastFinish = e.timestamp;
    lastActivity = Date.now();
  };
  cdp.on('Network.loadingFinished', (e) => finish(e, e.encodedDataLength));
  cdp.on('Network.loadingFailed', (e) => finish(e, 0));

  let error = null;
  try {
    await page.goto(url, { waitUntil: 'load', timeout: 180_000 });
    // Settle: nothing in flight and no network activity for one second.
    const deadline = Date.now() + 60_000;
    while (Date.now() < deadline && (inflight > 0 || Date.now() - lastActivity < 1000)) {
      await new Promise((r) => setTimeout(r, 100));
    }
  } catch (err) {
    error = String(err && err.message ? err.message : err).split('\n')[0];
  }

  let result = null;
  if (!error) {
    const inPage = await page.evaluate(() => {
      const nav = performance.getEntriesByType('navigation')[0];
      const m = window.__pageload || {};
      return {
        domContentLoaded: nav ? nav.domContentLoadedEventEnd : null,
        load: nav ? nav.loadEventEnd : null,
        fcp: m.fcp ?? null,
        lcp: m.lcp ?? null,
        longTasks: m.longTasks ?? [],
      };
    });
    const bytes = { total: 0, html: 0, js: 0, css: 0, image: 0, font: 0, other: 0 };
    let jsRequests = 0;
    for (const r of requests.values()) {
      const kind = KIND[r.type] ?? 'other';
      bytes[kind] += r.bytes;
      bytes.total += r.bytes;
      if (kind === 'js') jsRequests++;
    }
    // Total blocking time: the part of each long task past 50 ms, after first paint.
    const fcp = inPage.fcp ?? 0;
    const blocking = inPage.longTasks
      .filter(([startTime]) => startTime >= fcp)
      .reduce((sum, [, duration]) => sum + Math.max(0, duration - 50), 0);
    result = {
      fcp: inPage.fcp,
      lcp: inPage.lcp,
      domContentLoaded: inPage.domContentLoaded,
      load: inPage.load,
      fullyLoaded: start !== null && lastFinish !== null ? (lastFinish - start) * 1000 : null,
      blocking,
      requests: requests.size,
      jsRequests,
      bytes,
    };
  }
  await context.close();
  if (error) throw new Error(error);
  return result;
}

function summarize(runs) {
  const pick = (f) => median(runs.map(f));
  const round = (v) => (v === null ? null : Math.round(v));
  const bytes = {};
  for (const k of Object.keys(runs[0].bytes)) bytes[k] = round(pick((r) => r.bytes[k]));
  return {
    fcpMs: round(pick((r) => r.fcp)),
    lcpMs: round(pick((r) => r.lcp)),
    domContentLoadedMs: round(pick((r) => r.domContentLoaded)),
    loadMs: round(pick((r) => r.load)),
    fullyLoadedMs: round(pick((r) => r.fullyLoaded)),
    blockingMs: round(pick((r) => r.blocking)),
    requests: round(pick((r) => r.requests)),
    jsRequests: round(pick((r) => r.jsRequests)),
    bytes,
  };
}

async function main() {
  const opts = parseArgs(process.argv.slice(2));
  const configPath = resolve(opts.config);
  const config = JSON.parse(readFileSync(configPath, 'utf8'));
  const { chromium } = require('playwright');
  const browser = await chromium.launch({ headless: true });
  const apps = config.apps.filter((a) => !opts.app || a.id === opts.app);
  const profiles = config.profiles.filter((p) => !opts.profile || p.id === opts.profile);

  const out = {
    server: config.server ?? null,
    meta: {
      date: new Date().toISOString().slice(0, 10),
      platform: `${os.type()} ${os.release()} ${os.arch()}`,
      cpus: os.cpus().length,
      cpuModel: os.cpus()[0]?.model ?? 'unknown',
      node: process.version,
      chromium: browser.version(),
      runs: opts.runs,
      krate: config.krate ?? null,
    },
    profiles,
    apps: [],
  };

  for (const app of apps) {
    const entry = { ...app, pages: [] };
    delete entry.targets;
    for (const path of app.pages) {
      const row = { path, results: {} };
      const targets = Object.entries(app.targets).map(([name, spec]) => ({ name, ...targetOf(spec) }));
      for (const t of targets) {
        row.results[t.name] = {};
        // One discarded load warms the server (first-request compilation, caches).
        await loadOnce(browser, t.url + path, { rttMs: 0, downKbps: 100_000, upKbps: 100_000, cpuSlowdown: 1 }, t.cookie);
      }
      // The targets take turns within each profile, and the order flips every
      // run, so other load on the machine falls on both alike.
      const loads = [os.loadavg()[0]];
      for (const profile of profiles) {
        const runs = Object.fromEntries(targets.map((t) => [t.name, []]));
        for (let i = 0; i < opts.runs; i++) {
          const order = i % 2 ? targets.slice().reverse() : targets;
          for (const t of order) runs[t.name].push(await loadOnce(browser, t.url + path, profile, t.cookie));
        }
        loads.push(os.loadavg()[0]);
        for (const t of targets) {
          const s = summarize(runs[t.name]);
          row.results[t.name][profile.id] = s;
          process.stdout.write(
            `${app.id} ${path} ${t.name} ${profile.id}: lcp ${s.lcpMs} ms, fully loaded ${s.fullyLoadedMs} ms, ` +
              `js ${Math.round(s.bytes.js / 1024)} KB, blocking ${s.blockingMs} ms\n`,
          );
        }
      }
      // The machine's 1-minute load average while this page was measured.
      if (process.platform !== 'win32') {
        row.loadAverage = { min: +Math.min(...loads).toFixed(2), max: +Math.max(...loads).toFixed(2), mean: +(loads.reduce((x, y) => x + y, 0) / loads.length).toFixed(2) };
        process.stdout.write(`${app.id} ${path} load average ${row.loadAverage.min}-${row.loadAverage.max} (mean ${row.loadAverage.mean})\n`);
      }
      entry.pages.push(row);
    }
    out.apps.push(entry);
  }
  await browser.close();

  const outPath = resolve(opts.out);
  mkdirSync(dirname(outPath), { recursive: true });
  writeFileSync(outPath, JSON.stringify(out, null, 2) + '\n');
  process.stdout.write(`wrote ${outPath}\n`);
}

main().catch((err) => {
  process.stderr.write(`${err.stack ?? err}\n`);
  process.exit(1);
});
