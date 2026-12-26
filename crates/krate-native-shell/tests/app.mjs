#!/usr/bin/env node
/**
 * Runs a small app in the shell with the native renderer, in a real window.
 *
 *   node crates/krate-native-shell/tests/app.mjs <krate-shell-native> [directory for pictures]
 *
 * On macOS, check system fonts by their CSS names. To take a picture on Linux,
 * use an isolated X display with a window manager, xdotool and ImageMagick.
 * The test moves the pointer and clicks the button before capturing the window.
 */
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { createInterface } from 'node:readline';
import { setTimeout as delay } from 'node:timers/promises';

const [program, shots] = process.argv.slice(2);
assert.ok(program, 'usage: app.mjs <krate-shell-native> [directory for pictures]');
const mac = process.platform === 'darwin';
const x11 = shots && process.platform === 'linux';
const title = x11 ? `Native ${process.pid}` : 'Native';
if (x11) assert.ok(process.env.DISPLAY, 'a display is required to capture the native app');

function run(command, ...args) {
  const result = spawnSync(command, args, { stdio: ['ignore', 'pipe', 'inherit'], encoding: 'utf8', timeout: 15_000 });
  if (result.error) throw result.error;
  assert.equal(result.status, 0, `${command} failed`);
  return result.stdout.trim();
}

const texts = {
  latin: 'Sphinx of black quartz',
  greek: '\u0395\u03BB\u03BB\u03B7\u03BD\u03B9\u03BA\u03AC',
  arabic: '\u0627\u0644\u0639\u0631\u0628\u064A\u0629',
  hindi: '\u0939\u093F\u0928\u094D\u0926\u0940',
  thai: '\u0E44\u0E17\u0E22',
  japanese: '\u65E5\u672C\u8A9E\u304B\u306A',
  chinese: '\u7B80\u4F53\u4E2D\u6587',
  korean: '\uD55C\uAD6D\uC5B4',
  emoji: '\u{1F600}\u{1F680}\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}',
};
const fonts = ['system-ui', '-apple-system', 'BlinkMacSystemFont', 'ui-sans-serif', 'ui-serif', 'ui-rounded', 'ui-monospace', 'serif', 'sans-serif', 'monospace'];
const page = `<!doctype html><html><head><meta charset="utf-8"><title>native ok</title><style>
body { margin: 0; padding: 16px; font: 15px/22px system-ui }
span { white-space: pre }
</style></head><body><h1>Krate</h1><button id="b" onclick="this.textContent = 'pressed'">press</button>
${Object.entries(texts).map(([id, text]) => `<div><span id="${id}">${text}</span></div>`).join('')}
${fonts.map((f, n) => `<div style="font-family: ${f}"><span id="f${n}">iiiWWW ${f}</span> <span id="i${n}">iii</span> <span id="m${n}">MMM</span></div>`).join('')}
</body></html>`;

const dir = mkdtempSync(join(tmpdir(), 'krate native \u00E9 '));
mkdirSync(join(dir, 'dist'));
writeFileSync(join(dir, 'dist', 'index.html'), page);
writeFileSync(join(dir, 'app.json'), JSON.stringify({ appId: 'dev.krate.nativetest', renderer: 'native', window: { title, width: 640, height: 720 } }));

const child = spawn(resolve(program), ['--dev', dir], { stdio: ['pipe', 'pipe', 'inherit'] });
const ended = new Promise((done) => child.on('exit', (code, signal) => done(signal ?? code)));
const hangs = setTimeout(() => {
  console.error('the shell does not answer');
  child.kill('SIGKILL');
  process.exitCode = 1;
}, 120_000);
const lines = createInterface({ input: child.stdout })[Symbol.asyncIterator]();
const line = async () => (await lines.next()).value;
const send = (command) => {
  child.stdin.write(`${command}\n`);
  return line();
};
const query = async (js) => {
  const answer = await send(`query-in main @json ${JSON.stringify(js)}`);
  assert.ok(answer?.startsWith('ok '), `${js}: ${answer}`);
  return JSON.parse(answer.slice(3));
};
const width = (id) => query(`document.getElementById('${id}').getBoundingClientRect().width`);

try {
  assert.equal(await line(), 'ready');
  assert.equal(await query('document.title'), 'native ok');
  for (const id of Object.keys(texts)) assert.ok((await width(id)) > 10, `${id} has no width`);
  let windowId;
  const ratio = await query('window.devicePixelRatio');
  assert.ok(Number.isFinite(ratio) && ratio > 0, 'the page must report a positive pixel ratio');
  console.log(`native app devicePixelRatio ${ratio}`);
  if (x11) {
    if (process.env.KRATE_EXPECT_DPR) assert.equal(ratio, Number(process.env.KRATE_EXPECT_DPR));
    windowId = run('xdotool', 'search', '--sync', '--onlyvisible', '--name', `^${title}$`);
    assert.match(windowId, /^\d+$/, 'expected one visible app window');
    const [x, y] = await query("(() => { const r = document.getElementById('b').getBoundingClientRect(); return [r.left + r.width / 2, r.top + r.height / 2] })()");
    // DOM rectangles are in CSS pixels, while XTest expects physical pixels.
    run('xdotool', 'windowactivate', '--sync', windowId, 'mousemove', '--window', windowId, String(Math.round(x * ratio)), String(Math.round(y * ratio)), 'click', '1');
    const button = () => query("document.getElementById('b').textContent");
    const deadline = Date.now() + 5000;
    while (await button() !== 'pressed' && Date.now() < deadline) await delay(50);
    assert.equal(await button(), 'pressed', 'X11 click did not reach the page');
    console.log(`ok: X11 window ${windowId} received a click and ran the page script`);
  } else {
    assert.equal(await query("(document.getElementById('b').click(), document.getElementById('b').textContent)"), 'pressed');
  }
  const same = async (id) => Math.abs((await width(`i${fonts.indexOf(id)}`)) - (await width(`m${fonts.indexOf(id)}`))) < 0.1;
  assert.ok(await same('monospace'), 'monospace is not');
  if (process.platform === 'win32') {
    const m = (name) => width(`m${fonts.indexOf(name)}`);
    assert.notEqual(await m('system-ui'), await m('sans-serif'), 'the font of the system was not found');
    assert.notEqual(await m('system-ui'), await m('serif'));
  }
  if (mac) {
    const m = (name) => width(`m${fonts.indexOf(name)}`);
    const system = await m('system-ui');
    for (const name of ['-apple-system', 'BlinkMacSystemFont', 'ui-sans-serif']) assert.equal(await m(name), system, name);
    assert.notEqual(system, await m('serif'));
    assert.notEqual(system, await m('sans-serif'), 'the font of the system was not found');
    assert.ok(await same('ui-monospace'), 'ui-monospace is not');
    assert.notEqual(await m('ui-serif'), system);
  }
  if (shots) {
    mkdirSync(shots, { recursive: true });
    if (mac) run('/usr/sbin/screencapture', '-x', join(shots, 'app.png'));
    if (x11) {
      const image = join(shots, 'app.png');
      run('import', '-silent', '-window', windowId, image);
      assert.ok(Number(run('identify', '-format', '%k', image)) > 1, 'the app window is blank');
    }
    // Two pictures: the window takes a moment to be drawn, and the first one tells
    // whether it was white meanwhile.
    if (process.platform === 'win32') {
      const take = (name) => `$i = New-Object System.Drawing.Bitmap $b.Width, $b.Height; [System.Drawing.Graphics]::FromImage($i).CopyFromScreen($b.Location, [System.Drawing.Point]::Empty, $b.Size); $i.Save('${join(resolve(shots), name).replaceAll("'", "''")}')`;
      const script = `Add-Type -AssemblyName System.Windows.Forms,System.Drawing; $b = [System.Windows.Forms.SystemInformation]::VirtualScreen; ${take('app-1.png')}; Start-Sleep 1; ${take('app-2.png')}`;
      run('powershell', '-NoProfile', '-Command', script);
    }
    const picture = join(shots, process.platform === 'win32' ? 'app-2.png' : 'app.png');
    assert.ok(statSync(picture).size > 0, 'empty screenshot');
    console.log(`ok: captured ${picture}`);
  }
  assert.equal(await send('quit'), 'ok');
  assert.equal(await ended, 0);
  console.log('ok: an app in the native renderer');
} finally {
  clearTimeout(hangs);
  child.kill('SIGKILL');
  rmSync(dir, { recursive: true, force: true });
}
