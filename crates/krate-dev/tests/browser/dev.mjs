// Drives a running dev server in one browser engine:
//   node dev.mjs <base URL> <chromium|firefox|webkit> <project root>
// and prints what it saw as JSON.
//
// 1. Delayed subscription (Go's TestBrowserDevReloadBetweenDocumentAndSubscription):
//    the dev client script is held until the page was edited and rebuilt;
//    no other edit may rescue the stale first document. The tab must catch
//    up with exactly one reload (two streams in all).
// 2. Freshness: with the page open, 24 alternating saves; the time from
//    the last save until the tab shows it.
// 3. A save that breaks the page shows the overlay without a reload, and
//    the fix reloads into the fixed page.
// 4. In place: with a page open, a stylesheet edit swaps the sheet and a
//    text edit patches the heading, both without a reload (as Go does).
import { createRequire } from 'node:module';
import { LIMIT, patient } from '../../../krate-bundler/scripts/live.mjs';
import { writeFile, rename } from 'node:fs/promises';
import { setTimeout as sleep } from 'node:timers/promises';
import path from 'node:path';

const require = createRequire(new URL('../../../../package.json', import.meta.url));
const playwright = require('playwright');
const [base, engine, root] = process.argv.slice(2);
const pageFile = path.join(root, 'src/pages/index.tsx');
const page = (name) => `export default function Page() { return <main><h1>${name}</h1></main>; }\n`;
async function save(file, text) {
  await writeFile(file + '.tmp', text);
  // Windows refuses while the server reads the old file. An editor tries again.
  for (const end = Date.now() + 60_000; ; await sleep(20)) {
    try {
      return await rename(file + '.tmp', file);
    } catch (e) {
      if (!['EPERM', 'EACCES', 'EBUSY'].includes(e.code) || Date.now() > end) throw e;
    }
  }
}

const state = async () => (await fetch(base + '/__krate/state')).json();
/** Waits until the server has handled every change made so far: its watcher
 * tells of them in their order, so of a file written now as the last. */
let files = 0;
async function settled() {
  const file = `src/settle-driver-${files++}.txt`;
  await writeFile(path.join(root, file), '');
  // The limit counts from the last progress: a slow machine may have many
  // builds to do before.
  for (let told = false, last, since = Date.now(); ; await sleep(20)) {
    const { changed, builds, busy } = await state();
    told ||= changed.includes(file);
    if (told && !busy) return;
    const now = JSON.stringify([changed, builds]);
    if (now !== last) since = Date.now();
    last = now;
    if (Date.now() - since > LIMIT) throw new Error(told ? 'pages still build' : `the watcher did not tell of ${file}`);
  }
}
/** The dev client of the page that is shown is there and connected. */
const connected = (tab) => tab.waitForFunction(() => window.__krate_dev_overlay?.conn === 'open');
const browser = await playwright[engine].launch();
const out = { engine, errors: [], stormErrors: [] };
let phase = 'delayed';
// A reload cuts off imports still in flight, which some engines report
// as errors: in the phases that reload on purpose (the catch-up reload,
// the save storm) those are kept apart.
const aborted = (e) => /import|module script/i.test(String(e));
const onError = (e) =>
  ((phase === 'storm' || phase === 'delayed') && aborted(e) ? out.stormErrors : out.errors).push(`${phase}: ${e}`);
try {
  // 1. Delayed subscription.
  {
    const tab = patient(await browser.newPage());
    tab.on('pageerror', onError);
    let held = false;
    let connections = 0;
    tab.on('request', (req) => {
      if (new URL(req.url()).pathname === '/__krate/hotreload') connections++;
    });
    await tab.route('**/chunks/krate-dev.js*', async (route) => {
      if (held) return route.continue();
      held = true;
      const script = await route.fetch();
      await save(pageFile, page('after-edit'));
      for (const end = Date.now() + LIMIT; Date.now() < end; ) {
        if ((await (await fetch(base + '/')).text()).includes('after-edit')) {
          return route.fulfill({ response: script });
        }
        await sleep(50);
      }
      throw new Error('the watcher never rebuilt the document');
    });
    const initial = await tab.goto(base + '/', { waitUntil: 'commit' });
    out.serverTiming = initial.headers()['server-timing'] || '';
    await tab.getByRole('heading', { name: 'after-edit' }).waitFor({ timeout: LIMIT });
    // The stream of the page that is shown may still be on its way.
    for (const end = Date.now() + LIMIT; connections < 2 && Date.now() < end; ) await sleep(50);
    await settled();
    await connected(tab);
    out.held = held;
    out.connections = connections;
    await tab.close();
  }

  // 2. Freshness with the tab open.
  {
    const tab = patient(await browser.newPage());
    tab.on('pageerror', onError);
    await save(pageFile, page('fresh-start'));
    await settled();
    await tab.goto(base + '/');
    await tab.getByRole('heading', { name: 'fresh-start' }).waitFor({ timeout: LIMIT });
    await tab.waitForFunction(() => window.__krate_dev_overlay && window.__krate_dev_overlay.conn === 'open', null, { timeout: LIMIT });
    const saves = 24;
    // Reloads interrupt each other here; an import a reload cuts off may
    // report an error, which is kept apart.
    phase = 'storm';
    for (let i = 0; i < saves; i++) {
      await save(pageFile, page(`fresh-${i}`));
      await sleep(i % 2 ? 60 : 15);
    }
    const t0 = Date.now();
    await tab.getByRole('heading', { name: `fresh-${saves - 1}` }).waitFor({ timeout: LIMIT });
    out.freshMs = Date.now() - t0;
    await settled();
    await connected(tab);
    phase = 'single';
    // Edit-to-reload latency for a single save.
    const lat = [];
    for (let i = 0; i < 5; i++) {
      const t = Date.now();
      await save(pageFile, page(`single-${i}`));
      await tab.getByRole('heading', { name: `single-${i}` }).waitFor({ timeout: LIMIT });
      lat.push(Date.now() - t);
      // No reload is outstanding that would cut off this page's scripts.
      await settled();
      await connected(tab);
    }
    out.editToReloadMs = lat;

    // 3. A broken save shows the errors in place; the fix reloads.
    phase = 'broken';
    await save(pageFile, 'export default function Page() { return <main><h1>broken</h1></main>;\n');
    await tab.waitForFunction(
      () => (window.__krate_dev_overlay?.issues || []).some((i) => i.kind === 'build'),
      null,
      { timeout: LIMIT },
    );
    out.overlayShown = true;
    out.stillOldHeading = await tab.getByRole('heading', { name: 'single-4' }).isVisible();
    await save(pageFile, page('fixed'));
    await tab.getByRole('heading', { name: 'fixed' }).waitFor({ timeout: LIMIT });
    out.recovered = true;
    await tab.close();
  }

  // 4. Stylesheet and text edits without a reload.
  {
    phase = 'in-place';
    const styled = (name) =>
      `import './styled.css';\nexport default function Styled() { return <main><h1>${name}</h1></main>; }\n`;
    const cssFile = path.join(root, 'src/pages/styled.css');
    const tsxFile = path.join(root, 'src/pages/styled.tsx');
    await save(cssFile, 'h1 { color: rgb(255, 0, 0); }\n');
    await save(tsxFile, styled('styled-one'));
    const tab = patient(await browser.newPage());
    tab.on('pageerror', onError);
    await settled();
    await tab.goto(base + '/styled/');
    await tab.getByRole('heading', { name: 'styled-one' }).waitFor({ timeout: LIMIT });
    await tab.waitForFunction(() => window.__krate_dev_overlay && window.__krate_dev_overlay.conn === 'open', null, { timeout: LIMIT });
    await tab.evaluate(() => { window.__mark = 'kept'; });
    const color = () => tab.evaluate(() => getComputedStyle(document.querySelector('h1')).color);
    let t = Date.now();
    await save(cssFile, 'h1 { color: rgb(0, 0, 255); }\n');
    await tab.waitForFunction(() => getComputedStyle(document.querySelector('h1')).color === 'rgb(0, 0, 255)', null, { timeout: LIMIT });
    out.cssMs = Date.now() - t;
    out.cssColor = await color();
    out.cssKeptPage = (await tab.evaluate(() => window.__mark)) === 'kept';
    await settled();
    t = Date.now();
    await save(tsxFile, styled('styled-two'));
    await tab.getByRole('heading', { name: 'styled-two' }).waitFor({ timeout: LIMIT });
    out.textMs = Date.now() - t;
    out.textKeptPage = (await tab.evaluate(() => window.__mark)) === 'kept';
    await tab.close();
  }
} catch (e) {
  out.failure = String(e && e.stack ? e.stack : e);
} finally {
  await browser.close();
}
console.log(JSON.stringify(out));
