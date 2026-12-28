// Opens pages that fail, then presses "Try again" once they would work:
//   node status_pages.mjs <origin> <chromium|firefox|webkit> <path...>
// and prints for each, as JSON, the digest in the response and after
// hydration, and the page after the button.
import { createRequire } from 'node:module';
import { live, patient } from '../../../krate-bundler/scripts/live.mjs';

const require = createRequire(new URL('../../../../package.json', import.meta.url));
const playwright = require('playwright');
const [origin, engine, ...paths] = process.argv.slice(2);

const browser = await playwright[engine].launch();
try {
  const all = await Promise.all(paths.map(async (path) => {
    const context = await browser.newContext();
    const page = patient(await context.newPage());
    const errors = [];
    page.on('pageerror', (e) => errors.push(String(e)));
    page.on('console', (m) => {
      if (m.type() === 'error' && !/status of 500|\b500\b.*Internal Server Error/.test(m.text())) errors.push(m.text());
    });
    const res = await page.goto(origin + path, { waitUntil: 'networkidle' });
    const sent = (/id="d"[^>]*>(?:<!--[^>]*-->)?([0-9a-f]+)/.exec(await res.text()) || [])[1];
    await live(page);
    const digest = await page.textContent('#d');
    await context.addCookies([{ name: 'ok', value: '1', url: origin }]);
    await page.click('button');
    await page.waitForSelector('#fine').catch((e) => errors.push(String(e)));
    const after = await page.textContent('#fine', { timeout: 2000 }).catch(() => '');
    await context.close();
    return { path, status: res.status(), sent, digest, after, errors };
  }));
  console.log(JSON.stringify(all));
} finally {
  await browser.close();
}
