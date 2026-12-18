const opts = JSON.parse(process.env.KRATE_BROWSER_OPTS);
let pw;
for (const name of ['playwright', 'playwright-core', '@playwright/test']) {
  try { pw = require(require.resolve(name, { paths: [process.cwd()] })); break; } catch (e) {}
}
if (!pw || !pw.chromium) { console.log('KRATE_RESULT ' + JSON.stringify({ missing: 'playwright' })); process.exit(0); }
(async () => {
  const out = { console: [], pageErrors: [], failedRequests: [], badResponses: [], blocked: 0 };
  let browser;
  try {
    browser = await pw.chromium.launch({ headless: true });
  } catch (e) {
    console.log('KRATE_RESULT ' + JSON.stringify({ launchError: String(e && e.message || e).split('\n').slice(0, 6).join('\n') }));
    process.exit(0);
  }
  try {
    const ctx = await browser.newContext({ viewport: { width: opts.width, height: opts.height } });
    const page = await ctx.newPage();
    const origin = new URL(opts.url).origin;
    await page.route('**/*', (route) => {
      let u; try { u = new URL(route.request().url()); } catch (e) { return route.abort(); }
      if (u.protocol === 'data:' || u.protocol === 'blob:' || u.protocol === 'about:' || u.origin === origin) return route.continue();
      out.blocked++; return route.abort();
    });
    page.on('console', (m) => { if (out.console.length < 100) out.console.push({ type: m.type(), text: m.text().slice(0, 500), url: m.location().url, line: m.location().lineNumber }); });
    page.on('pageerror', (e) => { if (out.pageErrors.length < 50) out.pageErrors.push({ message: String(e.message || e).slice(0, 1000), stack: String(e.stack || '').split('\n').slice(0, 8).join('\n') }); });
    page.on('requestfailed', (r) => { if (out.failedRequests.length < 50 && !/ERR_FAILED/.test((r.failure() || {}).errorText || '') ) out.failedRequests.push({ url: r.url(), error: (r.failure() || {}).errorText }); });
    page.on('response', (r) => { if (r.status() >= 400 && out.badResponses.length < 50) out.badResponses.push({ url: r.url(), status: r.status() }); });
    const resp = await page.goto(opts.url, { waitUntil: 'load', timeout: opts.timeout });
    out.status = resp ? resp.status() : null;
    try { await page.waitForLoadState('networkidle', { timeout: Math.min(opts.timeout, 5000) }); } catch (e) {}
    if (opts.waitFor) await page.waitForSelector(opts.waitFor, { timeout: opts.timeout });
    out.title = await page.title();
    out.finalUrl = page.url();
    out.timing = await page.evaluate(() => {
      const n = performance.getEntriesByType('navigation')[0];
      const res = performance.getEntriesByType('resource');
      return {
        domContentLoadedMs: n ? Math.round(n.domContentLoadedEventEnd) : null,
        loadMs: n ? Math.round(n.loadEventEnd) : null,
        resources: res.length,
        jsBytes: res.filter((r) => r.initiatorType === 'script' || /\.m?js(\?|$)/.test(r.name)).reduce((a, r) => a + (r.encodedBodySize || 0), 0),
        scripts: document.scripts.length,
      };
    });
    if (opts.expression) {
      try {
        // A promise that never settles must not outlive timeoutMs.
        let timer;
        const expired = new Promise((_, reject) => { timer = setTimeout(() => reject(new Error('the expression did not finish within ' + opts.timeout + ' ms')), opts.timeout); });
        const v = await Promise.race([page.evaluate(opts.expression), expired]).finally(() => clearTimeout(timer));
        let s = JSON.stringify(v === undefined ? null : v);
        if (s && s.length > 32768) { out.evalTruncated = true; s = s.slice(0, 32768); }
        out.evalResult = s;
      } catch (e) { out.evalError = String(e && e.message || e).slice(0, 2000); }
    }
    if (opts.aria) {
      try { out.ariaSnapshot = (await page.locator('body').ariaSnapshot()).slice(0, 12000); } catch (e) { out.ariaError = String(e.message || e).slice(0, 300); }
    }
    if (opts.screenshot) {
      const buf = await page.screenshot({ fullPage: !!opts.fullPage, type: 'png' });
      out.screenshot = buf.length <= 1500000 ? buf.toString('base64') : null;
      out.screenshotBytes = buf.length;
    }
  } catch (e) {
    out.error = String(e && e.message || e).split('\n').slice(0, 6).join('\n');
  } finally {
    await browser.close();
  }
  console.log('KRATE_RESULT ' + JSON.stringify(out));
})();
