// Preact and React islands that fail, on tests/fixtures/island-errors:
//   node island_errors.mjs <origin> <chromium|firefox|webkit> <path...>
// Prints what went wrong, one line each, and exits with 1 then.
import { createRequire } from 'node:module';
import { patient } from '../../../krate-bundler/scripts/live.mjs';

const require = createRequire(new URL('../../../../package.json', import.meta.url));
const playwright = require('playwright');
const [origin, engine, ...paths] = process.argv.slice(2);
const TEXT = 'This component could not load.';

const failures = [];
const browser = await playwright[engine].launch();
await Promise.all(paths.map(async (path) => {
  const page = patient(await browser.newPage());
  const is = (what, got, want) => {
    if (JSON.stringify(got) !== JSON.stringify(want)) failures.push(`${path} ${what}: got ${JSON.stringify(got)}, want ${JSON.stringify(want)}`);
  };
  // The text of a part, and what its alerts say.
  const part = (id) => page.evaluate((id) => {
    const el = document.getElementById(`in-${id}`);
    return el && [el.textContent, ...[...el.querySelectorAll('span[role=alert][data-krate-island-error]')].map((e) => e.textContent)];
  }, id);
  const until = (id, want) => page.waitForFunction(([id, want]) => document.getElementById(`in-${id}`)?.textContent === want, [id, want]).catch(() => {});
  const click = (id) => page.dispatchEvent(`#${id}`, 'click');
  try {
    await page.goto(origin + path, { waitUntil: 'load' });
    for (const kind of ['', '-react']) {
      await until(`start${kind}`, TEXT);
      is(`start${kind}`, await part(`start${kind}`), [TEXT, TEXT]);
      for (const [id, want] of [['update', [TEXT, TEXT]], ['effect', [TEXT, TEXT]], ['safe', ['own boundary']]]) {
        // Until the island has mounted a click does nothing.
        await page.waitForFunction((id) => {
          if (document.getElementById(`in-${id}`)?.textContent === id) document.getElementById(id)?.click();
          return document.getElementById(`in-${id}`)?.textContent !== id;
        }, id + kind, { polling: 50 }).catch(() => {});
        await until(id + kind, want[0]);
        is(id + kind, await part(id + kind), want);
      }
    }
    is('boundaries of the page', await page.locator('#error, #around').count(), 0);
    if (await page.locator('#count').count()) {
      await click('count');
      await until('label', 'text 1');
      is('label', await part('label'), ['text 1']);
      // What the page computes for an island is the page's error.
      await click('count');
      await page.waitForSelector('#error');
      is('error.tsx', await page.textContent('#error'), 'no text for 2');
    }
  } catch (e) {
    failures.push(`${path}: ${e.message.split('\n').slice(0, 2).join(' ')} | ${(await page.innerHTML('#root').catch(() => '')).slice(0, 800)}`);
  }
  await page.close();
}));
await browser.close();
if (failures.length) {
  console.error(failures.join('\n'));
  process.exit(1);
}
