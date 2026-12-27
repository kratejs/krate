// Usage: node scripts/native-keyboard-note.mjs PLATFORM_PACKAGE EVIDENCE_DIR
// Optional: KRATE_KEYBOARD_ENGINE=chromium|native, KRATE_KEYBOARD_PACKAGES=<built packages>,
// KRATE_KEYBOARD_PLAYWRIGHT=<Playwright entry point>. Default runs both on macOS.
// The Mac sender injects AppKit keyboard input into the child PID. The SDK
// control channel reads state and sets zoom; it does not emulate Tab or text.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { cpSync, mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { extname, join, resolve, sep } from 'node:path';
import { pathToFileURL } from 'node:url';

const [platformPackage, destination] = process.argv.slice(2);
assert.ok(platformPackage && destination, 'usage: node scripts/native-keyboard-note.mjs PLATFORM_PACKAGE EVIDENCE_DIR');
const repo = resolve(import.meta.dirname, '..');
const packages = resolve(process.env.KRATE_KEYBOARD_PACKAGES ?? join(repo, 'packages'));
const selected = process.env.KRATE_KEYBOARD_ENGINE ?? 'both';
assert.ok(['both', 'chromium', 'native'].includes(selected));
if (selected !== 'chromium') assert.equal(process.platform, 'darwin', 'the process-local native key sender requires macOS');

const binary = name => resolve(platformPackage, 'bin', name + (process.platform === 'win32' ? '.exe' : ''));
const fixture = join(repo, 'scripts', 'fixtures', 'keyboard-note');
const root = mkdtempSync(join(tmpdir(), 'krate-keyboard-note-'));
const project = join(root, 'project');
const out = join(root, 'build');
const shell = binary('krate-shell-native');
const report = {
  platform: process.platform, arch: process.arch,
  compiler: createHash('sha256').update(readFileSync(binary('krate'))).digest('hex'),
  shell: createHash('sha256').update(readFileSync(shell)).digest('hex'),
  runs: [],
};

const codes = { Tab: 48, Enter: 36, Space: 49, Escape: 53, ArrowLeft: 123,
  ArrowRight: 124, ArrowDown: 125, ArrowUp: 126, Backspace: 51,
  e: 14, n: 45, o: 31, t: 17, s: 1 };
const scenarios = {
  note: [
    ['Tab', { focus: 'note-tab' }],
    ['Tab', { focus: 'help' }],
    ['Space', { focus: 'done', modal: true }],
    ['Tab', { focus: 'help-link' }],
    ['Escape', { focus: 'help', modal: false, cancelled: true }],
    ['Tab', { focus: 'editor' }],
    ['n', { value: 'n', selection: [1, 1] }],
    ['o', { value: 'no', selection: [2, 2] }],
    ['t', { value: 'not', selection: [3, 3] }],
    ['e', { value: 'note', selection: [4, 4] }],
    ['Tab', { focus: 'save' }],
    ['Enter', { saved: 'note' }],
    ['Tab', { focus: 'edit' }],
    ['Enter', { focus: 'editor' }],
    ['Backspace', { value: 'not', selection: [3, 3] }],
    ['e', { value: 'note', selection: [4, 4] }],
    ['s', { value: 'notes', selection: [5, 5] }],
    ['Tab', { focus: 'save' }],
    ['Space', { saved: 'notes' }],
  ],
  table: [
    ['Tab', { focus: 'note-tab' }],
    ['ArrowRight', { focus: 'table-tab', pane: 'table' }],
    ['ArrowLeft', { focus: 'note-tab', pane: 'note' }],
    ['ArrowRight', { focus: 'table-tab', pane: 'table' }],
    ['Tab', { focus: 'help' }],
    ['Tab', { focus: 'mon' }],
    ['ArrowRight', { focus: 'mon-draft', tabStop: 'mon-draft' }],
    ['ArrowDown', { focus: 'tue-draft', tabStop: 'tue-draft' }],
    ['ArrowLeft', { focus: 'tue', tabStop: 'tue' }],
    ['ArrowUp', { focus: 'mon', tabStop: 'mon' }],
  ],
};

function observe() {
  const editor = document.getElementById('editor');
  const active = document.activeElement;
  const dialog = document.getElementById('help-dialog');
  const outline = getComputedStyle(active).outlineWidth;
  return {
    focus: active.id || active.localName,
    focusVisible: active.matches(':focus-visible'),
    outline: parseFloat(outline),
    value: editor.value,
    selection: [editor.selectionStart, editor.selectionEnd],
    saved: document.getElementById('saved').textContent,
    pane: document.getElementById('note-pane').hidden ? 'table' : 'note',
    tabs: Array.from(document.querySelectorAll('[role=tab][aria-selected=true]'), tab => tab.id),
    visiblePanes: Array.from(document.querySelectorAll('[role=tabpanel]:not([hidden])'), pane => pane.id),
    tabStop: Array.from(document.querySelectorAll('[role=gridcell][tabindex="0"]'), cell => cell.id),
    modal: dialog.open && dialog.matches(':modal'),
    cancelled: dialog.dataset.dismissed === 'escape',
    motionReduced: matchMedia('(prefers-reduced-motion: reduce)').matches,
    modalAnimationSeconds: parseFloat(getComputedStyle(dialog).animationDuration),
    viewport: [innerWidth, innerHeight],
  };
}

async function exercise(run, page, press, errors) {
  const { scenario, reduced } = run;
  let expected = { focus: 'body', value: '', saved: '', pane: 'note', tabStop: 'mon', modal: false, cancelled: false };
  for (const [key, change] of [[null, {}], ...scenarios[scenario]]) {
    if (key) await press(key);
    expected = { ...expected, ...change };
    const state = await page.evaluate(observe);
    run.steps.push({ key, state });
    const message = `${run.engine}/${scenario}/${run.variant} after ${key ?? 'load'} at step ${run.steps.length - 1}`;
    const { pane, tabStop, selection, ...simple } = expected;
    for (const [field, value] of Object.entries(simple)) {
      assert.deepEqual(state[field], value, `${message}: ${field}`);
    }
    assert.deepEqual(state.tabs, [pane + '-tab'], message);
    assert.deepEqual(state.visiblePanes, [pane + '-pane'], message);
    assert.deepEqual(state.tabStop, [tabStop], message);
    if (change.selection) assert.deepEqual(state.selection, selection, message);
    if (key) {
      assert.equal(state.focusVisible, true, message);
      assert.equal(state.outline, 3, message);
    }
    assert.equal(state.motionReduced, reduced, message);
    assert.ok(Math.abs(state.modalAnimationSeconds - (reduced ? 0 : 0.12)) < 0.001, message);
    assert.deepEqual(await errors(), [], message);
  }
}

function build() {
  cpSync(fixture, project, { recursive: true });
  const scope = join(project, 'node_modules', '@krate');
  mkdirSync(scope, { recursive: true });
  for (const part of ['app', 'runtime']) {
    symlinkSync(join(packages, part), join(scope, part), 'junction');
  }
  report.buildLog = execFileSync(binary('krate'), [
    'native', 'build', project, '--shell', shell, '--window', 'cpu', '--out', out,
  ], { cwd: project, encoding: 'utf8', timeout: 120_000, stdio: 'pipe' });
  const app = join(out, 'app');
  const manifest = JSON.parse(readFileSync(join(app, 'app.json'), 'utf8'));
  assert.equal(manifest.renderer, 'native');
  assert.equal(manifest.rendererWindow, 'cpu');
  assert.equal(manifest.logic, undefined);
  return { app, assets: join(app, manifest.assets) };
}

async function recorded(engine, scenario, variant, fn) {
  const run = { engine, scenario, variant, steps: [] };
  report.runs.push(run);
  try {
    await fn(run);
    run.ok = true;
  } catch (error) {
    run.ok = false;
    run.error = error.stack;
    console.error(error.message);
  }
}

async function native(appDir) {
  const { launch } = await import(pathToFileURL(join(packages, 'app', 'dist', 'driver.js')));
  const helper = join(root, 'keys');
  execFileSync('swiftc', [join(repo, 'scripts', 'note-input.swift'), '-o', helper], { timeout: 30_000 });
  const wrapper = join(root, 'shell');
  writeFileSync(wrapper, '#!/bin/sh\necho "$$" > "$KEYBOARD_FIXTURE_PID"\nexec "$KEYBOARD_FIXTURE_SHELL" "$@"\n', { mode: 0o700 });
  const pidFile = join(root, 'pid');
  for (const scenario of Object.keys(scenarios)) {
    for (const zoom of [1, 1.5]) {
      await recorded('native', scenario, zoom, async (run) => {
        const app = await launch({ shell: wrapper, appDir, env: {
          KEYBOARD_FIXTURE_PID: pidFile, KEYBOARD_FIXTURE_SHELL: shell, KRATE_RENDERER_TRACE: '1',
        } });
        try {
          const pid = readFileSync(pidFile, 'utf8').trim();
          assert.match(pid, /^\d+$/);
          const page = app.page();
          await page.waitFor('main[data-ready]');
          const browser = await page.evaluate(() => navigator.userAgent);
          assert.match(browser, /KrateNative\/.*QuickJS/);
          run.agent = browser;
          run.input = 'Core Graphics keyboard events posted to child PID';
          const initial = await page.evaluate(() => [innerWidth, innerHeight]);
          assert.equal(await page.evaluate(factor => globalThis.keyboardNoteZoom(factor), zoom), zoom);
          run.viewport = await page.evaluate(() => [innerWidth, innerHeight]);
          assert.deepEqual(run.viewport, initial.map(size => Math.round(size / zoom)));
          run.reduced = await page.evaluate(() => matchMedia('(prefers-reduced-motion: reduce)').matches);
          await exercise(run, page, key => {
            const windowID = execFileSync(helper, [pid, String(codes[key])], { encoding: 'utf8', timeout: 5000 });
            assert.match(windowID.trim(), /^\d+$/);
          }, () => page.errors());
        } finally {
          run.logs = app.logs();
          await app.close();
        }
      });
    }
  }
}

async function chromium(assets) {
  const entry = resolve(process.env.KRATE_KEYBOARD_PLAYWRIGHT ?? join(repo, 'node_modules', 'playwright', 'index.mjs'));
  const { chromium } = await import(pathToFileURL(entry));
  const browser = await chromium.launch();
  try {
    for (const scenario of Object.keys(scenarios)) {
      for (const [variant, reduced] of [[1, false], [1.5, true]]) {
        await recorded('chromium', scenario, variant, async run => {
          run.reduced = reduced;
          run.input = 'Playwright keyboard through Chromium';
          const zoomPeer = report.runs.find(r => r.engine === 'native' && r.variant === variant);
          const [width, height] = zoomPeer?.viewport ?? [720, 500].map(size => Math.round(size / variant));
          const page = await browser.newPage({
            viewport: { width, height }, deviceScaleFactor: variant,
            reducedMotion: reduced ? 'reduce' : 'no-preference',
          });
          const errors = [];
          page.on('pageerror', error => errors.push(error.message));
          page.on('console', message => {
            if (message.type() === 'error') errors.push(message.text());
          });
          try {
            await page.route('**/*', async route => {
              const url = new URL(route.request().url());
              if (url.hostname !== 'keyboard-note.test') return route.abort();
              const path = resolve(assets, '.' + decodeURIComponent(url.pathname === '/' ? '/index.html' : url.pathname));
              if (!path.startsWith(assets + sep)) return route.abort();
              await route.fulfill({ path, contentType: {
                '.js': 'text/javascript', '.html': 'text/html', '.css': 'text/css',
              }[extname(path)] });
            });
            await page.goto('http://keyboard-note.test/');
            await page.waitForSelector('main[data-ready]');
            run.viewport = [width, height];
            await exercise(run, page, key => page.keyboard.press(key), () => errors);
          } finally {
            await page.close();
          }
        });
      }
    }
  } finally {
    await browser.close();
  }
}

try {
  const { app, assets } = build();
  if (selected !== 'chromium') await native(app);
  if (selected !== 'native') await chromium(assets);
  const failures = report.runs.filter(run => !run.ok);
  console.log(`Keyboard note: ${report.runs.length - failures.length}/${report.runs.length} scenarios passed`);
  if (failures.length) process.exitCode = 1;
} catch (error) {
  report.error = error.stack;
  throw error;
} finally {
  mkdirSync(destination, { recursive: true });
  writeFileSync(join(destination, 'keyboard-note.json'), JSON.stringify(report, null, 2) + '\n');
  rmSync(root, { recursive: true, force: true });
}
