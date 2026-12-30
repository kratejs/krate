let pw;
for (const name of ['playwright', 'playwright-core', '@playwright/test']) {
  try {
    pw = require(require.resolve(name, { paths: [process.cwd()] }));
    break;
  } catch (e) {}
}
if (!pw || !pw.chromium) {
  console.log('KRATE_RESULT ' + JSON.stringify({ missing: 'playwright' }));
  process.exit(0);
}

async function isolated(browser, options, origin, blocked) {
  const context = await browser.newContext({ ...options, serviceWorkers: 'block', acceptDownloads: false });
  if (!context.routeWebSocket) throw new Error('Playwright 1.48 or newer is required');
  await context.routeWebSocket('**/*', (socket) => socket.close());
  await context.route('**/*', async (route) => {
    try {
      const url = new URL(route.request().url());
      if (url.origin === origin && url.protocol === 'http:') {
        // Never let an allowed URL redirect an uninspected request off origin.
        const response = await route.fetch({ maxRedirects: 0, timeout: 15000 });
        const location = response.headers().location;
        if (!location || new URL(location, url).origin === origin) {
          return await route.fulfill({ response });
        }
      }
      blocked();
    } catch {}
    await route.abort().catch(() => {});
  });
  return context;
}
