// Usage: node scripts/native-keyboard-note.mjs PLATFORM_PACKAGE EVIDENCE_DIR
// Optional: KRATE_KEYBOARD_ENGINE=chromium|native, KRATE_KEYBOARD_PACKAGES=<built packages>,
// KRATE_KEYBOARD_PLAYWRIGHT=<Playwright entry point>. Default runs both.
// On Linux use crates/krate-native-platform/tests/on-display.sh for Xvfb.
// Windows needs Python 3 on PATH. Only the launched shell receives keys.
// KRATE_KEYBOARD_APPKIT=1 on Mac links an in-process test shell instead
// of posting Core Graphics key events to the supplied shell's PID. The SDK
// control channel reads state and sets zoom; it does not emulate Tab or text.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, renameSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { extname, join, resolve, sep } from 'node:path';
import { pathToFileURL } from 'node:url';

const [platformPackage, destination] = process.argv.slice(2);
assert.ok(platformPackage && destination, 'usage: node scripts/native-keyboard-note.mjs PLATFORM_PACKAGE EVIDENCE_DIR');
const repo = resolve(import.meta.dirname, '..');
const packages = resolve(process.env.KRATE_KEYBOARD_PACKAGES ?? join(repo, 'packages'));
const selected = process.env.KRATE_KEYBOARD_ENGINE ?? 'both';
assert.ok(['both', 'chromium', 'native'].includes(selected));
if (selected !== 'chromium') {
  assert.ok(['darwin', 'linux', 'win32'].includes(process.platform));
  if (process.platform === 'linux') assert.equal(process.env.KRATE_ON_DISPLAY, '1', 'use on-display.sh for isolated X11 input');
}

const orca = process.env.KRATE_ORCA_LOG ? await import('./native-orca.mjs') : null;
if (orca) assert.equal(selected, 'native');
const gtkMotion = process.env.KRATE_KEYBOARD_GTK_MOTION;
if (gtkMotion) {
  assert.equal(process.platform, 'linux');
  assert.equal(selected, 'native');
  assert.ok(['default', 'reduced'].includes(gtkMotion));
}

const binary = name => resolve(platformPackage, 'bin', name + (process.platform === 'win32' ? '.exe' : ''));
const fixture = join(repo, 'scripts', 'fixtures', 'keyboard-note');
const root = mkdtempSync(join(tmpdir(), 'krate-keyboard-note-'));
const project = join(root, 'project');
const out = join(root, 'build');
const appKit = selected !== 'chromium' && process.env.KRATE_KEYBOARD_APPKIT === '1';
const command = join(root, 'input');
const tools = process.env.KRATE_KEYBOARD_TOOLS;
const shell = appKit
  ? tools ? join(tools, 'native-input') : resolve(process.env.CARGO_TARGET_DIR ?? join(repo, 'target'), 'debug', 'examples', 'native-input')
  : binary('krate-shell-native');
const report = {
  platform: process.platform, arch: process.arch,
  compiler: createHash('sha256').update(readFileSync(binary('krate'))).digest('hex'),
  shellKind: appKit ? 'native-input with AppKit test helper' : 'supplied krate-shell-native',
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
  validation: [
    ['Tab', { focus: 'note-tab' }],
    ['Tab', { focus: 'help' }],
    ['Tab', { focus: 'editor' }],
    ['Tab', { focus: 'save' }],
    ['Enter', { focus: 'editor', invalid: 'true', alert: 'Enter a note before saving.', invalidEvents: 1 }],
    ['n', { value: 'n', selection: [1, 1], invalid: null, alert: '' }],
    ['Tab', { focus: 'save' }],
    ['Enter', { saved: 'n', submissions: 1 }],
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

function observe(cssZoom) {
  const editor = document.getElementById('editor');
  const active = document.activeElement;
  const error = document.getElementById('note-error');
  const dialog = document.getElementById('help-dialog');
  const outline = getComputedStyle(active).outlineWidth;
  return {
    focus: active.id || active.localName,
    focusVisible: active.matches(':focus-visible'),
    outline: parseFloat(outline),
    value: editor.value,
    selection: [editor.selectionStart, editor.selectionEnd],
    saved: document.getElementById('saved').textContent,
    required: editor.hasAttribute('required'),
    invalid: editor.getAttribute('aria-invalid'),
    description: editor.getAttribute('aria-describedby'),
    alert: error.textContent,
    alertRole: error.getAttribute('role'),
    alertLive: error.getAttribute('aria-live'),
    alertVisible: error.offsetHeight > 0 && getComputedStyle(error).visibility === 'visible',
    savedLive: document.getElementById('saved').getAttribute('aria-live'),
    invalidEvents: globalThis.keyboardNoteEvents.invalid,
    submissions: globalThis.keyboardNoteEvents.submit,
    pane: document.getElementById('note-pane').hidden ? 'table' : 'note',
    tabs: Array.from(document.querySelectorAll('[role=tab][aria-selected=true]'), tab => tab.id),
    visiblePanes: Array.from(document.querySelectorAll('[role=tabpanel]:not([hidden])'), pane => pane.id),
    tabStop: Array.from(document.querySelectorAll('[role=gridcell][tabindex="0"]'), cell => cell.id),
    modal: dialog.open && dialog.matches(':modal'),
    cancelled: dialog.dataset.dismissed === 'escape',
    motionReduced: matchMedia('(prefers-reduced-motion: reduce)').matches,
    modalAnimationSeconds: parseFloat(getComputedStyle(dialog).animationDuration),
    viewport: [innerWidth, innerHeight].map(size => Math.round(size / cssZoom)),
  };
}

async function exercise(run, page, press, errors) {
  const { scenario, reduced } = run;
  let expected = { focus: 'body', value: '', saved: '', pane: 'note', tabStop: 'mon', modal: false, cancelled: false };
  await page.evaluate(() => {
    const counts = { invalid: 0, submit: 0 };
    globalThis.keyboardNoteEvents = counts;
    document.getElementById('editor').addEventListener('invalid', () => counts.invalid++);
    document.getElementById('note-form').addEventListener('submit', () => counts.submit++);
    return true;
  });
  if (scenario === 'validation') {
    Object.assign(expected, {
      required: true, invalid: null, description: 'note-error', alert: '', alertRole: 'alert',
      alertLive: 'assertive', savedLive: 'polite', invalidEvents: 0, submissions: 0,
    });
  }
  for (const [key, change] of [[null, {}], ...scenarios[scenario]]) {
    const offset = orca?.mark();
    if (key) await press(key);
    expected = { ...expected, ...change };
    const state = await page.evaluate(observe, run.cssZoom);
    run.steps.push({ key, state });
    assert.deepEqual(state.viewport, run.viewport);
    const message = `${run.engine}/${scenario}/${run.variant} after ${key ?? 'load'} at step ${run.steps.length - 1}`;
    const { pane, tabStop, selection, ...simple } = expected;
    for (const [field, value] of Object.entries(simple)) {
      assert.deepEqual(state[field], value, `${message}: ${field}`);
    }
    if (scenario === 'validation' && expected.alert) assert.equal(state.alertVisible, true, message);
    assert.deepEqual(state.tabs, [pane + '-tab'], message);
    assert.deepEqual(state.visiblePanes, [pane + '-pane'], message);
    assert.deepEqual(state.tabStop, [tabStop], message);
    if (change.selection) assert.deepEqual(state.selection, selection, message);
    if (key) {
      assert.equal(state.focusVisible, true, message);
      if (run.engine === 'chromium') {
        assert.equal(state.outline, run.referenceOutline, message);
      } else if (selected === 'native') {
        // No Chromium peer in standalone mode. The renderer snaps down to
        // physical pixels and returns CSS values to six significant digits.
        assert.equal(state.outline, Number((Math.floor(3 * run.dpr) / run.dpr).toPrecision(6)), message);
      }
    }
    assert.equal(state.motionReduced, reduced, message);
    assert.ok(Math.abs(state.modalAnimationSeconds - (reduced ? 0 : 0.12)) < 0.001, message);
    if (gtkMotion && state.modal) {
      state.motion = await page.evaluate(() => {
        const dialog = document.getElementById('help-dialog');
        return {
          opacity: parseFloat(getComputedStyle(dialog).opacity),
          durationsMs: dialog.getAnimations().map(animation => animation.effect.getTiming().duration),
        };
      });
      if (reduced) {
        assert.equal(state.modalAnimationSeconds, 0, message);
        assert.equal(state.motion.opacity, 1, message);
        assert.ok(state.motion.durationsMs.every(ms => ms === 0), message);
      }
    }
    assert.deepEqual(await errors(), [], message);
    if (orca) await orca.observeSpeech(run, offset);
  }
}

function build() {
  if (appKit && !tools) {
    assert.equal(process.platform, 'darwin');
    const object = join(root, 'input.o');
    execFileSync('clang', ['-fobjc-arc', '-fblocks', '-c', 'scripts/native-example-input.m', '-o', object], { cwd: repo });
    execFileSync('cargo', ['rustc', '--locked', '-p', 'krate-native-shell', '--example', 'native-input',
      '--', '-C', 'link-arg=' + object], { cwd: repo, stdio: 'inherit' });
  }
  report.shell = createHash('sha256').update(readFileSync(shell)).digest('hex');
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

const xKeys = { Enter: 'Return', Space: 'space', Backspace: 'BackSpace', ArrowLeft: 'Left',
  ArrowRight: 'Right', ArrowDown: 'Down', ArrowUp: 'Up' };

const macChars = { Tab: '\t', Enter: '\r', Space: ' ', Escape: '\x1B', Backspace: '\x7F',
  ArrowUp: '\uF700', ArrowDown: '\uF701', ArrowLeft: '\uF702', ArrowRight: '\uF703' };

async function keyboard(app, page, run, poll) {
  // The SDK driver owns the process. Check that we have its exact child,
  // even if several copies of the fixture share a title.
  const child = app.ch.proc;
  assert.equal(child.spawnfile, shell);
  assert.ok(Number.isSafeInteger(child.pid) && child.pid > 0);
  const pid = String(child.pid);
  run.pid = child.pid;
  const tool = (program, ...args) => {
    assert.equal(child.exitCode, null);
    assert.equal(child.signalCode, null);
    return execFileSync(program, args, { encoding: 'utf8', timeout: 60_000, windowsHide: true }).trim();
  };
  if (process.platform === 'darwin' && !appKit) {
    run.input = 'Core Graphics keyboard events posted to child PID';
    return key => {
      const id = tool(join(root, 'keys'), pid, String(codes[key]));
      assert.match(id, /^\d+$/);
      run.window = id;
    };
  }

  let send;
  if (appKit) {
    run.input = 'AppKit NSEvents delivered directly to KrateCanvas in the test shell';
    send = async (phase, key) => {
      const reply = command + '.reply';
      writeFileSync(command + '.tmp', JSON.stringify({
        keyCode: codes[key], characters: macChars[key] ?? key, down: phase === 'keydown',
      }));
      renameSync(command + '.tmp', command);
      await poll(() => existsSync(reply), { timeout: 60_000 });
      const result = readFileSync(reply, 'utf8');
      rmSync(reply);
      assert.equal(result, 'ok');
    };
  } else if (process.platform === 'linux') {
    const x = (...args) => tool('xdotool', ...args);
    const id = x('search', '--sync', '--onlyvisible', '--pid', pid);
    assert.match(id, /^\d+$/, 'expected one visible window for the test PID');
    assert.equal(x('getwindowpid', id), pid);
    x('windowactivate', '--sync', id);
    run.input = 'X11 key events targeted to child window on isolated display';
    run.window = id;
    send = (phase, key) => {
      assert.equal(x('getwindowpid', id), pid);
      assert.equal(x('getactivewindow'), id);
      x(phase, '--window', id, xKeys[key] ?? key);
    };
  } else {
    const win = (...args) => tool('python', join(repo, 'scripts', 'note-input-win.py'), pid, ...args);
    const id = win();
    assert.match(id, /^\d+$/);
    run.input = 'Win32 key messages posted to child window';
    run.window = id;
    send = (phase, key) => win(id, phase, key);
  }

  // Do not queue the release ahead of the character that TranslateMessage
  // posts for a Windows keydown. Wait for delivery on each platform.
  await page.evaluate(() => {
    const events = [];
    globalThis.keyboardNoteKeys = events;
    for (const phase of ['keydown', 'keyup']) {
      document.addEventListener(phase, event => events.push([event.type, event.key]), true);
    }
    return true;
  });
  run.delivered = [];
  return async key => {
    for (const phase of ['keydown', 'keyup']) {
      run.pending = [phase, key];
      await send(phase, key);
      const delivered = await page.waitFor(() => globalThis.keyboardNoteKeys.shift() ?? null, { timeout: 60_000 });
      run.delivered.push(delivered);
      assert.deepEqual(delivered, [phase, key === 'Space' ? ' ' : key]);
      delete run.pending;
    }
  };
}

async function native(appDir) {
  const { launch, poll } = await import(pathToFileURL(join(packages, 'app', 'dist', 'driver.js')));
  if (process.platform === 'darwin' && !appKit) {
    if (tools) cpSync(join(tools, 'keys'), join(root, 'keys'));
    else execFileSync('swiftc', [join(repo, 'scripts', 'note-input.swift'), '-o', join(root, 'keys')], { timeout: 60_000 });
  }
  for (const scenario of Object.keys(scenarios)) {
    for (const zoom of [1, 1.5]) {
      await recorded('native', scenario, zoom, async (run) => {
        const env = { KRATE_RENDERER_TRACE: '1' };
        if (gtkMotion) {
          // Only this app sees the preference. The default profile starts empty.
          run.gtkMotion = gtkMotion;
          env.XDG_CONFIG_HOME = mkdtempSync(join(root, 'config-'));
          if (gtkMotion === 'reduced') {
            const gtk = join(env.XDG_CONFIG_HOME, 'gtk-3.0');
            mkdirSync(gtk);
            writeFileSync(join(gtk, 'settings.ini'), '[Settings]\ngtk-enable-animations=false\n');
          }
        }
        if (appKit) env.KRATE_APPKIT_INPUT = command;
        const app = await launch({ shell, appDir, env });
        try {
          const page = app.page();
          await page.waitFor('main[data-ready]');
          const browser = await page.evaluate(() => navigator.userAgent);
          assert.match(browser, /KrateNative\/.*QuickJS/);
          run.agent = browser;
          const press = await keyboard(app, page, run, poll);
          const initial = await page.evaluate(() => [innerWidth, innerHeight]);
          run.displayScale = await page.evaluate(() => devicePixelRatio);
          assert.ok(run.displayScale > 0);
          run.cssZoom = 1;
          assert.equal(await page.evaluate(factor => globalThis.keyboardNoteZoom(factor), zoom), zoom);
          run.viewport = await page.evaluate(() => [innerWidth, innerHeight]);
          run.dpr = await page.evaluate(() => devicePixelRatio);
          assert.equal(run.dpr, run.displayScale * zoom);
          assert.deepEqual(run.viewport, initial.map(size => Math.round(size / zoom)));
          run.reduced = await page.evaluate(() => matchMedia('(prefers-reduced-motion: reduce)').matches);
          if (gtkMotion) assert.equal(run.reduced, gtkMotion === 'reduced', 'GTK motion preference');
          await exercise(run, page, press, () => page.errors());
          if (orca) assert.deepEqual(run.orca.gaps, [], 'Missing Orca speech. See step evidence.');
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
          const zoomPeer = report.runs.find(r => r.engine === 'native' && r.scenario === scenario && r.variant === variant);
          const [width, height] = zoomPeer?.viewport ?? [720, 500].map(size => Math.round(size / variant));
          // Playwright's deviceScaleFactor alone does not snap CSS outline
          // widths. Use one backing pixel per layout pixel and apply the
          // full display and page scale as CSS zoom to the root.
          run.displayScale = zoomPeer?.displayScale ?? 1;
          const scale = run.displayScale * variant;
          const page = await browser.newPage({
            viewport: { width: Math.round(width * scale), height: Math.round(height * scale) },
            deviceScaleFactor: 1,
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
            const measured = await page.evaluate(scale => {
              const root = document.documentElement;
              root.style.zoom = String(scale);
              const probe = document.createElement('span');
              probe.style.cssText = 'position:absolute;visibility:hidden;outline:3px solid';
              document.body.append(probe);
              const referenceOutline = parseFloat(getComputedStyle(probe).outlineWidth);
              probe.remove();
              return { dpr: devicePixelRatio, cssZoom: Number(getComputedStyle(root).zoom), referenceOutline };
            }, scale);
            Object.assign(run, measured);
            assert.equal(run.dpr * run.cssZoom, scale);
            assert.ok(run.referenceOutline > 0);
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
  if (selected === 'both') {
    for (const run of report.runs.filter(r => r.engine === 'native' && r.ok)) {
      const peer = report.runs.find(r => r.engine === 'chromium' && r.scenario === run.scenario && r.variant === run.variant);
      try {
        assert.ok(peer?.ok, 'missing successful Chromium reference');
        assert.equal(peer.steps.length, run.steps.length);
        for (const [i, { key, state }] of run.steps.entries()) {
          if (!key) continue;
          const message = `native/${run.scenario}/${run.variant} after ${key} at step ${i}`;
          assert.equal(peer.steps[i].key, key, message);
          assert.equal(state.outline, peer.steps[i].state.outline, message);
        }
      } catch (error) {
        run.ok = false;
        run.error = error.stack;
        console.error(error.message);
      }
    }
  }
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
