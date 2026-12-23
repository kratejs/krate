#!/usr/bin/env node
/**
 * Runs a small app in the shell with the native renderer, in a real window.
 *
 *   node crates/krate-native-shell/tests/app.mjs <krate-shell-native> [directory for pictures]
 *
 * The page answers what it is asked. On macOS the fonts of the system are asked
 * for too, by the names style sheets have for them, and a picture is taken that
 * shows several scripts and emoji.
 */
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { createInterface } from 'node:readline';

const [program, shots] = process.argv.slice(2);
assert.ok(program, 'usage: app.mjs <krate-shell-native> [directory for pictures]');
const mac = process.platform === 'darwin';

const texts = {
  latin: 'Sphinx of black quartz',
  greek: '\u0395\u03bb\u03bb\u03b7\u03bd\u03b9\u03ba\u03ac',
  arabic: '\u0627\u0644\u0639\u0631\u0628\u064a\u0629',
  hindi: '\u0939\u093f\u0928\u094d\u0926\u0940',
  thai: '\u0e44\u0e17\u0e22',
  japanese: '\u65e5\u672c\u8a9e\u304b\u306a',
  chinese: '\u7b80\u4f53\u4e2d\u6587',
  korean: '\ud55c\uad6d\uc5b4',
  emoji: '\u{1f600}\u{1f680}\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}',
};
const fonts = ['system-ui', '-apple-system', 'BlinkMacSystemFont', 'ui-sans-serif', 'ui-serif', 'ui-rounded', 'ui-monospace', 'serif', 'sans-serif', 'monospace'];
const page = `<!doctype html><html><head><meta charset="utf-8"><title>native ok</title><style>
body { margin: 0; padding: 16px; font: 15px/22px system-ui }
span { white-space: pre }
</style></head><body><h1>Krate</h1><button id="b" onclick="this.textContent = 'pressed'">press</button>
${Object.entries(texts).map(([id, text]) => `<div><span id="${id}">${text}</span></div>`).join('')}
${fonts.map((f, n) => `<div style="font-family: ${f}"><span id="f${n}">iiiWWW ${f}</span> <span id="i${n}">iii</span> <span id="m${n}">MMM</span></div>`).join('')}
</body></html>`;

const dir = mkdtempSync(join(tmpdir(), 'krate native \u00e9 '));
mkdirSync(join(dir, 'dist'));
writeFileSync(join(dir, 'dist', 'index.html'), page);
writeFileSync(join(dir, 'app.json'), JSON.stringify({ appId: 'dev.krate.nativetest', renderer: 'native', window: { title: 'Native', width: 640, height: 720 } }));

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
  assert.equal(await query("(document.getElementById('b').click(), document.getElementById('b').textContent)"), 'pressed');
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
    if (mac) spawnSync('/usr/sbin/screencapture', ['-x', join(shots, 'app.png')], { stdio: 'inherit' });
    // Two pictures: the window takes a moment to be drawn, and the first one tells
    // whether it was white meanwhile.
    if (process.platform === 'win32') {
      const take = (name) => `$i = New-Object System.Drawing.Bitmap $b.Width, $b.Height; [System.Drawing.Graphics]::FromImage($i).CopyFromScreen($b.Location, [System.Drawing.Point]::Empty, $b.Size); $i.Save('${join(resolve(shots), name).replaceAll("'", "''")}')`;
      const script = `Add-Type -AssemblyName System.Windows.Forms,System.Drawing; $b = [System.Windows.Forms.SystemInformation]::VirtualScreen; ${take('app-1.png')}; Start-Sleep 1; ${take('app-2.png')}`;
      spawnSync('powershell', ['-NoProfile', '-Command', script], { stdio: 'inherit' });
    }
  }
  assert.equal(await send('quit'), 'ok');
  assert.equal(await ended, 0);
  console.log('ok: an app in the native renderer');
} finally {
  clearTimeout(hangs);
  child.kill('SIGKILL');
  rmSync(dir, { recursive: true, force: true });
}
