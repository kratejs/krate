// Checks useParams() and the params props of dynamic pages in one engine:
//   node route_params.mjs <base URL> <chromium|firefox|webkit> <cases JSON>
// A case is a list of steps: a path to load, a selector to click or "back"
// and "forward", each with the texts the live page must show. Prints the
// problems as JSON.
import { createRequire } from 'node:module';
import { LIMIT, patient } from '../../../krate-bundler/scripts/live.mjs';

const require = createRequire(new URL('../../../../package.json', import.meta.url));
const playwright = require('playwright');
const [base, engine, cases] = process.argv.slice(2);
const browser = await playwright[engine].launch();
const context = await browser.newContext();
const problems = [];

async function run(steps) {
  const page = patient(await context.newPage());
  page.on('pageerror', (e) => problems.push(`${page.url()}: ${e}`));
  page.on('console', (m) => {
    if (m.type() === 'error') problems.push(`${page.url()}: ${m.text()}`);
  });
  for (const [step, want] of steps) {
    if (step.startsWith('/')) await page.goto(base + step);
    else if (step === 'back') await page.goBack();
    else if (step === 'forward') await page.goForward();
    else await page.click(step);
    // The page is live once a click counts; then its texts are the browser's.
    const seen = await page
      .waitForFunction((want) => {
        for (const b of document.querySelectorAll('button')) if (b.textContent === '0') b.click();
        const at = (s) => [...document.querySelectorAll(s)].map((e) => e.textContent).join(' ');
        const got = Object.fromEntries(Object.keys(want).map((s) => [s, at(s)]));
        window.__got = got;
        const live = [...document.querySelectorAll('button')].every((b) => b.textContent !== '0');
        return live && Object.keys(want).every((s) => got[s] === want[s]);
      }, want, { timeout: LIMIT, polling: 100 })
      .then(() => true, () => false);
    if (!seen) problems.push(`${step} (${page.url()}): ${JSON.stringify(await page.evaluate(() => window.__got))}, not ${JSON.stringify(want)}`);
  }
  await page.close();
}

try {
  // A few tabs at a time: a dev page holds an event stream, and a browser
  // opens six connections to a host.
  const all = JSON.parse(cases);
  await Promise.all([0, 1, 2, 3].map(async () => {
    for (let c; (c = all.shift()); ) await run(c);
  }));
} catch (e) {
  problems.push(String(e));
}
await browser.close();
console.log(JSON.stringify(problems));
