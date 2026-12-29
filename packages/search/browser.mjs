import { live, patient } from '../../crates/krate-bundler/scripts/live.mjs';
import { execFileSync } from 'node:child_process';
import {
  mkdirSync,
  readFileSync,
  writeFileSync,
  mkdtempSync,
  symlinkSync,
  rmSync,
  existsSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { strict as assert } from 'node:assert';
import * as playwright from 'playwright';

const root = mkdtempSync(join(tmpdir(), 'krate-search-'));
const output = join(root, 'dist');
let browser;
try {
  mkdirSync(join(root, 'node_modules/@krate'), { recursive: true });
  for (const name of ['runtime', 'components', 'primitives', 'search'])
    symlinkSync(
      resolve(import.meta.dirname, '..', name),
      join(root, 'node_modules/@krate', name),
      'junction',
    );
  mkdirSync(join(root, 'src/pages'), { recursive: true });
  const write = (file, src) => writeFileSync(join(root, file), src);
  write('package.json', '{"name":"search-tests","private":true}');
  write('krate.config.ts', 'export default {search:true}');
  write(
    'src/pages/index.tsx',
    `import { Search } from '@krate/components/search'
 export default function Page(){return <main><h1>Find</h1><Search commands={()=>[{id:'theme',title:'Change theme',run:()=>document.body.dataset.theme='dark'}]} private={{endpoint:'/api/search',sources:['projects']}} /></main>}`,
  );
  write(
    'src/pages/guide.tsx',
    'export default function Guide(){return <main data-pagefind-body data-krate-search="public"><h1>Guide</h1><p>' +
      'early '.repeat(130) +
      '</p><h2 id="late">Late heading</h2><p>zebrafish</p></main>}',
  );
  write(
    'src/pages/private.tsx',
    'export default function Page(){return <main data-pagefind-body>PRIVATE_SENTINEL</main>}',
  );
  const start = performance.now();
  execFileSync(resolve(process.argv[2]), ['build', root], { stdio: 'inherit' });
  console.log('Build ms', Math.round(performance.now() - start));
  const index = join(output, 'docs/data/search-index.json');
  const data = readFileSync(index, 'utf8');
  assert.ok(!data.includes('PRIVATE_SENTINEL'));
  assert.ok(data.includes('/guide/#late'));
  browser = await playwright[process.env.KRATE_BROWSER || 'chromium'].launch();
  const page = patient(
    await browser.newPage({ hasTouch: true, viewport: { width: 390, height: 720 }, reducedMotion: 'reduce' }),
  );
  const errors = [];
  page.on('pageerror', (e) => {
    errors.push(e.message);
    console.error(e);
  });
  let transferred = 0;
  let scriptBytes = 0;
  const assets = new Set();
  let workspace = 'one';
  await page.route('**/*', async (route) => {
    const { pathname, origin } = new URL(route.request().url());
    assert.equal(origin, 'https://test.invalid');
    if (pathname === '/api/search')
      return route.fulfill({ json: { results: workspace ? [{ href: '/project', title: workspace }] : [] } });
    const file = join(output, pathname, pathname.endsWith('/') ? 'index.html' : '');
    if (!existsSync(file)) return route.abort();
    if (route.request().resourceType() === 'script') scriptBytes += readFileSync(file).length;
    if (pathname.startsWith('/pagefind/') || pathname.includes('search-index')) {
      assets.add(pathname);
      transferred += readFileSync(file).length;
    }
    await route.fulfill({ path: file });
  });
  await page.goto('https://test.invalid/');
  await live(page);
  assert.equal(assets.size, 0);
  console.log('Initial external script bytes', scriptBytes);
  const trigger = page.getByRole('button', { name: /search/i });
  await trigger.focus();
  await page.keyboard.press('Control+k');
  const field = page.getByRole('combobox');
  await field.waitFor();
  await field.fill('zebrafish');
  await page.getByRole('option', { name: 'one' }).waitFor();
  await page.locator('a[href="/guide/#late"]').waitFor();
  console.log('First query bytes', transferred, [...assets]);
  assert.ok(!assets.has('/docs/data/search-index.json'));
  await field.press('End');
  assert.equal(await page.locator('[aria-selected=true]').textContent(), 'one');
  workspace = '';
  await page.evaluate(() => window.dispatchEvent(new Event('krate:session-change')));
  await page.getByRole('option', { name: 'one' }).waitFor({ state: 'detached' });
  await field.fill('PRIVATE_SENTINEL');
  await page.getByText('No results.', { exact: true }).waitFor();
  await field.fill('theme');
  await field.dispatchEvent('keydown', { key: 'Enter', isComposing: true });
  assert.ok(await page.getByRole('dialog').isVisible());
  await field.press('Enter');
  await page.waitForFunction(() => document.body.dataset.theme === 'dark');
  await page.waitForFunction(() => document.activeElement?.matches('button'));
  await trigger.tap();
  await field.waitFor();
  await field.press('Escape');
  await page.getByRole('dialog').waitFor({ state: 'hidden' });
  assert.deepEqual(errors, []);
  if (browser.browserType().name() === 'chromium') {
    const build = () => execFileSync(resolve(process.argv[2]), ['build', root], { stdio: 'inherit' });
    write(
      'src/pages/guide.tsx',
      'export default function Guide(){return <main data-krate-private>zebrafish</main>}',
    );
    build();
    assert.deepEqual(JSON.parse(readFileSync(index, 'utf8')), []);
    for (const asset of assets) {
      if (asset.endsWith('.pf_fragment')) assert.ok(!existsSync(join(output, asset)));
    }
    write('krate.config.ts', 'export default {}');
    write('src/pages/index.tsx', 'export default function Page(){return <main>Home</main>}');
    build();
    assert.ok(!existsSync(index));
    assert.ok(!existsSync(join(output, 'pagefind/pagefind.js')));
    assert.ok(!readFileSync(join(output, 'index.html'), 'utf8').includes('krate-search'));
  }
} finally {
  await browser?.close();
  rmSync(root, { recursive: true, force: true });
}
