import { live, patient, routed } from '../../../crates/krate-bundler/scripts/live.mjs';
import { exercise } from './compound.mjs';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdtempSync, mkdirSync, readFileSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { gzipSync } from 'node:zlib';
import * as playwright from 'playwright';
import fixtures from './fixtures.json' with { type: 'json' };

const cli = process.argv[2];
assert.ok(cli, 'Pass the path to the production Krate CLI');
const engine = process.env.KRATE_BROWSER || 'chromium';
const scratch = mkdtempSync(join(tmpdir(), 'krate-primitives-'));
const axe = createRequire(import.meta.url).resolve('axe-core/axe.min.js');
const budgets = JSON.parse(readFileSync(new URL('./budgets.json', import.meta.url)));
const failures = [];
let browser;
try {
  mkdirSync(join(scratch, 'src/pages'), { recursive: true });
  mkdirSync(join(scratch, 'node_modules/@krate'), { recursive: true });
  writeFileSync(join(scratch, 'package.json'), '{"name":"primitive-tests","private":true}');
  for (const pkg of ['runtime', 'primitives']) {
    symlinkSync(resolve(import.meta.dirname, '../..', pkg), join(scratch, 'node_modules/@krate', pkg), 'junction');
  }
  for (const [name, markup] of Object.entries(fixtures)) {
    const names = new Set([...markup.matchAll(/<([A-Z]\w*)/g)].map(m => m[1]));
    const setup = name === 'presence' ? 'const [shown,setShown] = createSignal(true);' : '';
    writeFileSync(join(scratch, 'src/pages', name + '.tsx'),
      (setup ? 'import {createSignal} from "@krate/runtime";' : '') +
      'import { ' + [...names].join(', ') + ' } from "@krate/primitives";export default function Page(){' + setup + 'return <main>' + markup + '</main>}');
  }
  execFileSync(resolve(cli), ['build', scratch], { stdio: 'inherit' });
  // Check initial markup separately so hydration cannot mask missing content.
  const html = name => readFileSync(join(scratch, 'dist', name, 'index.html'), 'utf8');
  assert.match(html('composition'), /<button[^>]*class="merged"[^>]*><span>Save <\/span>draft<\/button>/);
  assert.match(html('presence'), /<div[^>]*class="notice"[^>]*>Notice<\/div>/);
  assert.match(html('submenu'), /role="menuitemcheckbox"[^>]*aria-checked="true"/);
  browser = await playwright[engine].launch();
  const page = await browser.newPage({ hasTouch: true, reducedMotion: 'reduce', viewport: { width: 390, height: 720 } });
  patient(page);
  const scripts = new Map();
  page.on('pageerror', e => failures.push(page.url() + ': ' + e.message));
  await page.route('**/*', async route => {
    const url = new URL(route.request().url());
    const path = url.pathname.endsWith('/') ? url.pathname + 'index.html' : url.pathname;
    if (url.origin !== 'https://test.invalid' || !/^\/[\w./-]+$/.test(path) || path.includes('..')) return route.abort();
    const file = join(scratch, 'dist', path);
    if (path.endsWith('.js')) scripts.set(path, readFileSync(file));
    await route.fulfill({ path: file });
  });
  const audit = async () => {
    const violations = await page.evaluate(async () => {
      const result = await window.axe.run(document, { runOnly: { type: 'tag', values: ['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa'] } });
      return result.violations.map(v => [v.id, v.nodes.map(n => n.target)]);
    });
    assert.deepEqual(violations, []);
  };
  for (const name of Object.keys(fixtures)) {
    try {
      scripts.clear();
      await page.goto('https://test.invalid/' + name + '/');
      // Include the idle router in the page that owns it, even on WebKit.
      await live(page);
      await page.keyboard.press('Shift');
      await routed(page);
      // Count shared chunks even when the browser reused a cached module.
      const linked = await page.locator('link[rel=modulepreload],script[src]').evaluateAll(nodes =>
        nodes.map(node => new URL(node.src || node.href).pathname));
      for (const path of linked) {
        if (!scripts.has(path)) scripts.set(path, readFileSync(join(scratch, 'dist', path)));
      }
      const inline = await page.locator('script:not([src])').allTextContents();
      const bytes = [...scripts.values(), ...inline].reduce((sum, script) => sum + gzipSync(script).length, 0);
      console.log(name, bytes);
      if (!(bytes <= budgets[name])) failures.push(name + ' gzip JS bytes ' + bytes + ' exceeds ' + budgets[name]);
      await page.addScriptTag({ path: axe });
      await audit();
      await exercise(page, name, audit);
      const role = r => page.getByRole(r);
      if (name === 'context-menu') {
        await page.locator('[data-krate-context-menu-trigger]').press('Shift+F10');
        await role('menuitem').waitFor();
        await page.waitForFunction(() => document.activeElement?.getAttribute('role') === 'menuitem');
        await page.keyboard.press('Escape');
        await role('menu').waitFor({ state: 'hidden' });
      } else if (name === 'slotted' || name === 'dialog') {
        if (name === 'slotted') assert.equal(await page.locator('button#custom[data-kfor]').count(), 1);
        await role('button').first().press('Enter');
        await role('dialog').waitFor();
        await audit();
        await page.keyboard.press('Tab');
        assert.ok(await role('dialog').evaluate(el => el.contains(document.activeElement)));
        await page.keyboard.press('Escape');
        await role('dialog').waitFor({ state: 'hidden' });
        assert.ok(await role('button').first().evaluate(el => el === document.activeElement));
      } else if (name === 'cancelled') {
        await page.locator('#surface button#custom').click();
        assert.equal(await role('dialog').count(), 0);
      } else if (name === 'controlled') {
        await role('button').first().click();
        assert.equal(await page.locator('body').getAttribute('data-requested'), 'true');
        assert.equal(await role('dialog').count(), 0);
      } else if (name === 'tabs' || name === 'controlled-tabs') {
        await page.locator('main').evaluate(el => el.dir = 'rtl');
        await role('tab').first().press('ArrowLeft');
        assert.equal(await role('tab').last().getAttribute('aria-selected'), name === 'tabs' ? 'true' : 'false');
      } else if (name === 'toolbar') {
        await page.locator('main').evaluate(el => el.dir = 'rtl');
        await role('link').first().press('ArrowLeft');
        assert.ok(await role('link').last().evaluate(el => document.activeElement === el && el.tabIndex === 0));
        assert.equal(await role('link').first().getAttribute('tabindex'), '-1');
      } else if (name === 'toggle' || name === 'controlled-toggle') {
        await page.emulateMedia({ forcedColors: 'active' });
        const button = role('button');
        await button.evaluate(el => {
          let clicks = 0;
          el.addEventListener('click', () => { el.dataset.clicks = String(++clicks); });
        });
        await button.tap();
        await page.locator('button[data-clicks="1"]').waitFor();
        assert.equal(await button.getAttribute('aria-pressed'), name === 'toggle' ? 'true' : 'false');
        await button.press('Space');
        await page.locator('button[data-clicks="2"]').waitFor();
        assert.equal(await button.getAttribute('aria-pressed'), 'false');
        await page.emulateMedia({ forcedColors: 'none' });
      } else if (name === 'toast') {
        await role('button').press('Space');
        await role('status').waitFor({ state: 'hidden' });
      } else if (name === 'select') {
        await role('combobox').press('ArrowDown');
        await role('listbox').waitFor();
        await audit();
        await page.keyboard.press('Escape');
        await role('listbox').waitFor({ state: 'hidden' });
      } else if (name === 'command') {
        assert.equal(await page.locator('a[role=option]').count(), 3);
        await role('combobox').fill('Tabs');
        await role('option').getByText('Tabs').waitFor();
        assert.equal(await role('option').count(), 1);
      }
    } catch (error) {
      console.error(name, error);
      failures.push(name + ': ' + error.message);
    }
  }
  assert.deepEqual(failures, []);
} finally {
  await browser?.close();
  rmSync(scratch, { recursive: true, force: true });
}
