#!/usr/bin/env node
// Real input on real windows, for a Windows machine with a desktop: keys and
// pointer through SendInput, fingers through InjectTouchInput, the clipboard,
// tooltips, menus, cursors, resizing.
//
//   node windows-input.mjs <path of krate-shell-native.exe> [report.txt]
//
// It takes the keyboard and the pointer for about a minute. Input is only sent
// while a window of the shell it started is in front, and only windows of that
// process are looked at or changed. The text of the clipboard is put back.
//
// A failure says who failed: [shell] is the program under test, [test] is this
// script or its PowerShell helper and says nothing about the shell. The exit code
// is 0 when all passed, 1 when the shell failed a check, 2 when the test could not
// do its work.
import { spawn } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { createInterface } from 'node:readline';

const [program, report = 'windows-input-report.txt'] = process.argv.slice(2);
if (process.platform !== 'win32') throw new Error('this test drives Windows');
if (!program) throw new Error('usage: node windows-input.mjs <krate-shell-native.exe> [report]');
if (!existsSync(program)) throw new Error(`there is no program at ${resolve(program)}`);
const rest = (ms) => new Promise((done) => setTimeout(done, ms));

// --- what runs in PowerShell: one command per line, one line of JSON back ----

const HELPER = String.raw`
$ErrorActionPreference = 'Stop'
Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
public static class K {
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
  [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }
  [StructLayout(LayoutKind.Sequential)] public struct MOUSE { public int dx, dy; public uint data, flags, time; public IntPtr extra; }
  [StructLayout(LayoutKind.Sequential)] public struct KEY { public ushort vk, scan; public uint flags, time; public IntPtr extra; }
  [StructLayout(LayoutKind.Explicit)] public struct U { [FieldOffset(0)] public MOUSE mouse; [FieldOffset(0)] public KEY key; }
  [StructLayout(LayoutKind.Sequential)] public struct INPUT { public uint type; public U u; }
  [StructLayout(LayoutKind.Sequential)] public struct CURSORINFO { public int size, flags; public IntPtr cursor; public POINT at; }
  [StructLayout(LayoutKind.Sequential)] public struct GUITHREADINFO { public int size, flags; public IntPtr active, focus, capture, menu, move, caret; public RECT rc; }
  [StructLayout(LayoutKind.Sequential)] public struct POINTER_INFO {
    public int pointerType; public uint pointerId, frameId, pointerFlags; public IntPtr sourceDevice, hwndTarget;
    public POINT pixel, himetric, pixelRaw, himetricRaw; public uint time, historyCount; public int inputData; public uint keyStates;
    public ulong performanceCount; public int buttonChange;
  }
  [StructLayout(LayoutKind.Sequential)] public struct TOUCH { public POINTER_INFO info; public uint flags, mask; public RECT contact, contactRaw; public uint orientation, pressure; }
  [DllImport("user32", SetLastError = true)] public static extern bool InitializeTouchInjection(uint count, uint mode);
  [DllImport("user32", SetLastError = true)] public static extern bool InjectTouchInput(uint count, [In] TOUCH[] contacts);
  // One finger at a place of the screen: down 0x10006, update 0x20006, up 0x40000.
  public static void Touch(uint flags, int x, int y) {
    var t = new TOUCH[1];
    t[0].info.pointerType = 2; t[0].info.pointerFlags = flags; t[0].info.pixel.X = x; t[0].info.pixel.Y = y;
    t[0].mask = 7; t[0].orientation = 90; t[0].pressure = 512;
    t[0].contact.L = x - 2; t[0].contact.R = x + 2; t[0].contact.T = y - 2; t[0].contact.B = y + 2;
    if (!InjectTouchInput(1, t)) throw new System.ComponentModel.Win32Exception();
  }
  // Injected contacts are dropped when nothing is heard of them for a while.
  public static void Rest(int x, int y, int ms) {
    for (int i = 0; i < ms; i += 50) { System.Threading.Thread.Sleep(50); Touch(0x20006, x, y); }
  }
  public delegate bool Each(IntPtr w, IntPtr l);
  [DllImport("user32")] public static extern bool EnumWindows(Each e, IntPtr l);
  [DllImport("user32")] public static extern bool IsWindowVisible(IntPtr w);
  [DllImport("user32")] public static extern uint GetWindowThreadProcessId(IntPtr w, out uint pid);
  [DllImport("user32")] public static extern bool GetClientRect(IntPtr w, out RECT r);
  [DllImport("user32")] public static extern bool ClientToScreen(IntPtr w, ref POINT p);
  [DllImport("user32")] public static extern uint GetDpiForWindow(IntPtr w);
  [DllImport("user32")] public static extern bool SetProcessDpiAwarenessContext(IntPtr c);
  [DllImport("user32")] public static extern bool SetForegroundWindow(IntPtr w);
  [DllImport("user32")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32")] public static extern uint SendInput(uint n, INPUT[] i, int size);
  [DllImport("user32")] public static extern bool SetWindowPos(IntPtr w, IntPtr after, int x, int y, int cx, int cy, uint flags);
  [DllImport("user32")] public static extern bool ShowWindow(IntPtr w, int how);
  [DllImport("user32", SetLastError=true)] static extern bool GetCursorInfo(ref CURSORINFO i);
  [DllImport("user32")] static extern IntPtr LoadCursorW(IntPtr h, IntPtr id);
  [DllImport("user32")] static extern IntPtr GetCursor();
  [DllImport("user32", SetLastError=true)] static extern IntPtr SendMessageTimeoutW(
    IntPtr window, uint message, IntPtr wp, IntPtr lp, uint flags, uint ms, out UIntPtr result);
  [DllImport("user32", SetLastError=true)] static extern bool AttachThreadInput(uint from, uint to, bool attach);
  [DllImport("kernel32")] static extern uint GetCurrentThreadId();
  [DllImport("user32")] static extern bool PeekMessageW(out MSG message, IntPtr w, uint lo, uint hi, uint flags);
  [StructLayout(LayoutKind.Sequential)] struct MSG {
    public IntPtr w; public uint msg; public UIntPtr wp; public IntPtr lp; public uint time; public POINT at; public uint extra;
  }
  static string Shape(IntPtr cursor) {
    if (cursor == IntPtr.Zero) return "none";
    int[] ids = {32512,32513,32649,32644,32648,32514};
    string[] names = {"arrow","ibeam","hand","ew","no","wait"};
    for (int n=0; n<ids.Length; n++)
      if (LoadCursorW(IntPtr.Zero, new IntPtr(ids[n])) == cursor) return names[n];
    return "other";
  }
  public static string Cursor(uint app, IntPtr w) {
    uint pid;
    uint thread = GetWindowThreadProcessId(w, out pid);
    if (thread == 0 || pid != app || !Ours(app)) throw new InvalidOperationException("test window lost focus");
    var i = new CURSORINFO(); i.size = Marshal.SizeOf(typeof(CURSORINFO));
    if (!GetCursorInfo(ref i)) throw new System.ComponentModel.Win32Exception();
    string desktop = Shape(i.cursor);
    if ((i.flags & 2) == 0 && desktop != "none") return desktop;
    // A virtual desktop can suppress its global cursor. Read the actual
    // cursor of the test window's input queue between input sequences.
    MSG ignored;
    PeekMessageW(out ignored, IntPtr.Zero, 0, 0, 0);
    uint here = GetCurrentThreadId();
    if (!AttachThreadInput(here, thread, true)) throw new System.ComponentModel.Win32Exception();
    string local, before;
    try {
      // Attaching can retain the helper's old cursor. Ask the focused
      // window to apply its current client cursor to this shared queue.
      // No cursor shape is passed to the window.
      before = Shape(GetCursor());
      UIntPtr result;
      const uint WM_SETCURSOR = 0x20, SMTO_ABORTIFHUNG = 2;
      const int HTCLIENT = 1, WM_MOUSEMOVE = 0x200;
      if (SendMessageTimeoutW(w, WM_SETCURSOR, w, new IntPtr(HTCLIENT | (WM_MOUSEMOVE << 16)),
          SMTO_ABORTIFHUNG, 1500, out result) == IntPtr.Zero)
        throw new System.ComponentModel.Win32Exception();
      if (result == UIntPtr.Zero) throw new InvalidOperationException("test window did not set its cursor");
      local = Shape(GetCursor());
    }
    finally {
      if (!AttachThreadInput(here, thread, false)) throw new System.ComponentModel.Win32Exception();
    }
    if (local == "none") throw new InvalidOperationException("no cursor on the input queue, desktop flags " + i.flags);
    return local + " (queue, before " + before + ", desktop " + desktop + ", flags " + i.flags + ")";
  }
  [DllImport("user32")] public static extern bool GetGUIThreadInfo(uint thread, ref GUITHREADINFO i);
  [DllImport("user32")] public static extern bool SystemParametersInfo(uint what, uint n, ref int v, uint how);
  public static List<IntPtr> Windows(uint pid) {
    var all = new List<IntPtr>();
    EnumWindows((w, l) => { uint p; GetWindowThreadProcessId(w, out p); if (p == pid && IsWindowVisible(w)) all.Add(w); return true; }, IntPtr.Zero);
    return all;
  }
  public static bool Ours(uint pid) { uint p; GetWindowThreadProcessId(GetForegroundWindow(), out p); return p == pid; }
  public static void Mouse(uint flags, int data) {
    var i = new INPUT[1]; i[0].type = 0; i[0].u.mouse.flags = flags; i[0].u.mouse.data = unchecked((uint)data);
    if (SendInput(1, i, Marshal.SizeOf(typeof(INPUT))) != 1)
      throw new InvalidOperationException("Windows rejected mouse input");
  }
  public static void Key(ushort vk, ushort scan, uint flags) {
    var i = new INPUT[1]; i[0].type = 1; i[0].u.key.vk = vk; i[0].u.key.scan = scan; i[0].u.key.flags = flags;
    if (SendInput(1, i, Marshal.SizeOf(typeof(INPUT))) != 1)
      throw new InvalidOperationException("Windows rejected keyboard input");
  }
}
'@
[void][K]::SetProcessDpiAwarenessContext([IntPtr](-4))
function Say($json) {
  $wide = [System.Text.RegularExpressions.MatchEvaluator] { param($m) '\u{0:x4}' -f [int][char]$m.Value }
  [Console]::Out.WriteLine([regex]::Replace($json, '[^\x00-\x7f]', $wide))
}
function Ours { if (-not [K]::Ours($script:app)) { throw 'another window is in front; nothing was sent' } }
while ($null -ne ($line = [Console]::In.ReadLine())) {
  try {
    $c = $line | ConvertFrom-Json
    $out = $true
    switch ($c.do) {
      'app' { $script:app = [uint32]$c.pid }
      'ping' { $out = @{ touch = [K]::InitializeTouchInjection(1, 1); input = [Runtime.InteropServices.Marshal]::SizeOf([type]'K+INPUT'); contact = [Runtime.InteropServices.Marshal]::SizeOf([type]'K+TOUCH'); pointer = [IntPtr]::Size } }
      'touch' { Ours; [K]::Touch([uint32]$c.flags, $c.x, $c.y) }
      'rest' { Ours; [K]::Rest($c.x, $c.y, $c.ms) }
      'windows' {
        $out = @(foreach ($w in [K]::Windows($script:app)) {
          $r = New-Object K+RECT; [void][K]::GetClientRect($w, [ref]$r)
          $p = New-Object K+POINT; [void][K]::ClientToScreen($w, [ref]$p)
          @{ id = $w.ToInt64(); x = $p.X; y = $p.Y; width = $r.R; height = $r.B; dpi = [K]::GetDpiForWindow($w) }
        })
      }
      'front' { [void][K]::SetForegroundWindow([IntPtr]$c.id); Start-Sleep -Milliseconds 300; $out = [K]::Ours($script:app) }
      'move' { Ours; if (-not [K]::SetCursorPos($c.x, $c.y)) { throw 'Windows rejected pointer movement' }; [K]::Mouse(1, 0) }
      'button' { Ours; [K]::Mouse([uint32]$c.flags, 0) }
      'wheel' { Ours; [K]::Mouse(0x800, $c.by) }
      'key' { Ours; [K]::Key([uint16]$c.vk, 0, [uint32]$c.flags) }
      'char' { Ours; [K]::Key(0, [uint16]$c.unit, 4); [K]::Key(0, [uint16]$c.unit, 6) }
      'size' { [void][K]::SetWindowPos([IntPtr]$c.id, [IntPtr]::Zero, 0, 0, $c.width, $c.height, 0x16) }
      'show' { [void][K]::ShowWindow([IntPtr]$c.id, $c.how) }
      'cursor' { $out = [K]::Cursor($script:app, [IntPtr]$c.id) }
      'caret' {
        $p = [uint32]0; $t = [K]::GetWindowThreadProcessId([IntPtr]$c.id, [ref]$p)
        $i = New-Object K+GUITHREADINFO; $i.size = [Runtime.InteropServices.Marshal]::SizeOf($i); [void][K]::GetGUIThreadInfo($t, [ref]$i)
        $out = @{ has = ($i.caret -ne [IntPtr]::Zero); x = $i.rc.L; y = $i.rc.T }
      }
      'animations' { $v = 1; [void][K]::SystemParametersInfo(0x1042, 0, [ref]$v, 0); $out = ($v -ne 0) }
      'getclip' { $out = [string](Get-Clipboard -Raw) }
      'setclip' { Set-Clipboard -Value $c.text }
    }
    Say (ConvertTo-Json -InputObject @{ ok = $out } -Compress -Depth 4)
  } catch {
    Say (ConvertTo-Json -InputObject @{ error = "$_" } -Compress)
  }
  [Console]::Out.Flush()
}
`;

// --- the page ----------------------------------------------------------------

const PAGE = `<!doctype html><html><head><meta charset="utf-8"><title>input test</title><style>
body { margin: 0; font: 14px/20px system-ui; height: 1400px }
.at { position: absolute; left: 20px; width: 240px; height: 30px; box-sizing: border-box; margin: 0 }
#spin { position: absolute; left: 300px; top: 20px; width: 40px; height: 40px; background: teal; animation: spin 1s linear infinite }
@keyframes spin { to { transform: rotate(360deg) } }
</style></head><body>
<input class="at" id="field" style="top:20px">
<input class="at" id="other" style="top:60px">
<button class="at" id="titled" style="top:100px;cursor:pointer" title="A tooltip">titled</button>
<div class="at" id="resize" style="top:140px;cursor:ew-resize;background:#ddd">resize</div>
<div class="at" id="drag" draggable="true" style="top:180px;background:#fc6">drag me</div>
<div class="at" id="drop" style="top:220px;background:#6cf">drop here</div>
<input class="at" id="secret" type="password" style="top:260px">
<div id="spin"></div>
<script>
const log = window.log = [];
const say = (e) => log.push(e);
for (const type of ['keydown', 'keyup']) addEventListener(type, (e) => say(type + ' ' + e.key + ' ' + e.code));
for (const type of ['click', 'dblclick', 'contextmenu']) addEventListener(type, (e) => say(type + ' ' + e.target.id));
addEventListener('pointerdown', (e) => say('pointer ' + e.pointerType + ' ' + e.button));
addEventListener('mousemove', (e) => { window.hovered = [e.clientX, e.clientY, e.target.id || '']; });
for (const type of ['touchstart', 'touchend', 'pointercancel']) addEventListener(type, () => say(type));
addEventListener('focus', () => say('focus'));
addEventListener('blur', () => say('blur'));
document.addEventListener('visibilitychange', () => say('visibility ' + document.visibilityState));
const drop = document.getElementById('drop');
document.getElementById('drag').addEventListener('dragstart', (e) => { e.dataTransfer.setData('text/plain', 'carried'); say('dragstart'); });
drop.addEventListener('dragover', (e) => e.preventDefault());
drop.addEventListener('drop', (e) => { e.preventDefault(); say('drop ' + e.dataTransfer.getData('text/plain')); });
window.frames_seen = 0;
(function tick() { window.frames_seen++; requestAnimationFrame(tick); })();
</script></body></html>`;

// --- running -------------------------------------------------------------------

const dir = mkdtempSync(join(tmpdir(), 'krate-input-'));
mkdirSync(join(dir, 'dist'));
writeFileSync(join(dir, 'dist', 'index.html'), PAGE);
writeFileSync(join(dir, 'app.json'), JSON.stringify({
  appId: 'dev.krate.inputtest', renderer: 'native', window: { title: 'Krate input test', width: 640, height: 480 },
}));
writeFileSync(join(dir, 'helper.ps1'), HELPER);

// A failure of this script or its helper, not of the shell.
class TestError extends Error {}
const lines = (child, fault) => {
  const it = createInterface({ input: child.stdout })[Symbol.asyncIterator]();
  // A child that is gone must not end the script before the report is written.
  let failed;
  child.on('error', (e) => { failed = e; });
  child.stdin.on('error', (e) => { failed = e; });
  return async () => {
    let timer;
    const late = new Promise((_, no) => { timer = setTimeout(() => no(new fault('no answer in 30 s')), 30000); });
    const { value, done } = await Promise.race([it.next(), late]).finally(() => clearTimeout(timer));
    if (done) throw new fault(`the process ended${failed ? `: ${failed.message}` : ''}`);
    return value.trim();
  };
};
const helper = spawn('powershell', ['-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-File', join(dir, 'helper.ps1')], { stdio: ['pipe', 'pipe', 'pipe'] });
// What it says when it does not compile or may not run goes into the report.
let complaints = '';
helper.stderr.on('data', (d) => { complaints = (complaints + d).slice(-2000); });
const helperLine = lines(helper, TestError);
const ps = async (what) => {
  const ascii = JSON.stringify(what).replace(/[\u0080-\uFFFF]/g, (c) => `\\u${c.charCodeAt(0).toString(16).padStart(4, '0')}`);
  helper.stdin.write(`${ascii}\n`);
  let answer;
  try {
    answer = JSON.parse(await helperLine());
  } catch (e) {
    throw new TestError(`PowerShell helper, at "${what.do}": ${e.message}\n${complaints}`);
  }
  if (answer.error) throw new TestError(`PowerShell helper, at "${what.do}": ${answer.error}`);
  return answer.ok;
};
const shell = spawn(resolve(program), ['--dev', dir], { stdio: ['pipe', 'pipe', 'inherit'] });
const shellLine = lines(shell, Error);
const query = async (js) => {
  shell.stdin.write(`query @json ${JSON.stringify(js)}\n`);
  const answer = await shellLine();
  if (!answer.startsWith('ok')) throw new Error(answer.slice(0, 300));
  return JSON.parse(answer.slice(3) || 'null');
};

const results = [];
const check = async (name, run) => {
  try {
    const note = await run();
    results.push(`ok    ${name}${note ? ` (${note})` : ''}`);
  } catch (e) {
    results.push(`FAIL  ${name}: ${e instanceof TestError ? '[test]' : '[shell]'} ${e.message}`);
  }
  console.log(results.at(-1));
};
const expect = (ok, what) => { if (!ok) throw new Error(what); };
const eventually = async (what, ask) => {
  let last;
  for (let i = 0; i < 30; i++) {
    last = await ask();
    if (last === true) return;
    await rest(100);
  }
  throw new Error(`${what}; last: ${JSON.stringify(last)}`);
};

const VK = { Back: 8, Tab: 9, Enter: 13, Shift: 0xA0, Control: 17, Escape: 27, Delete: 46 };
const vk = (key) => VK[key] ?? key.toUpperCase().charCodeAt(0);
const press = async (key, ...held) => {
  for (const h of held) await ps({ do: 'key', vk: vk(h), flags: 0 });
  await ps({ do: 'key', vk: vk(key), flags: 0 });
  await ps({ do: 'key', vk: vk(key), flags: 2 });
  for (const h of held.reverse()) await ps({ do: 'key', vk: vk(h), flags: 2 });
  await rest(60);
};
const type = async (text) => {
  for (let i = 0; i < text.length; i++) await ps({ do: 'char', unit: text.charCodeAt(i) });
  await rest(100);
};

let win;
const scale = () => win.dpi / 96;
const refresh = async () => { win = (await ps({ do: 'windows' })).find((w) => w.id === win.id); };
// A place of the page, in its pixels, on the screen.
const move = async (x, y) => ps({ do: 'move', x: Math.round(win.x + x * scale()), y: Math.round(win.y + y * scale()) });
const button = async (flags) => { await ps({ do: 'button', flags }); await rest(60); };
const click = async (x, y, right) => {
  await move(x, y);
  await button(right ? 8 : 2);
  await button(right ? 16 : 4);
};
const value = (id) => query(`document.getElementById('${id}').value`);
const logged = (entry) => query(`log.includes(${JSON.stringify(entry)})`);
const forget = () => query('log.length = 0');
const count = async () => (await ps({ do: 'windows' })).length;

let clipboard;
try {
  console.log('This test takes the keyboard and the pointer for about a minute.');
  console.log('Do not touch them. Starting in 5 seconds; Ctrl+C here stops it.');
  await rest(5000);
  // Before anything is blamed on the shell: the helper compiles and its structures
  // have the size Windows expects (40 and 144 bytes in a 64-bit process).
  const own = await ps({ do: 'ping' });
  if (own.pointer === 8 && (own.input !== 40 || own.contact !== 144)) {
    throw new TestError(`wrong structure sizes in the helper: ${JSON.stringify(own)}`);
  }
  while (await shellLine() !== 'ready') { /* what it says before */ }
  await ps({ do: 'app', pid: shell.pid });
  await eventually('a window', async () => (await ps({ do: 'windows' })).length > 0);
  [win] = await ps({ do: 'windows' });
  await rest(1000);
  if (!await ps({ do: 'front', id: win.id })) throw new TestError('could not bring the test window to the front');
  await refresh();
  clipboard = await ps({ do: 'getclip' });

  await check('size and scale', async () => {
    const [w, h, r] = await query('[innerWidth, innerHeight, devicePixelRatio]');
    expect(Math.abs(r - scale()) < 0.01, `devicePixelRatio ${r}, the window has ${scale()}`);
    expect(Math.abs(w - 640) <= 1 && Math.abs(h - 480) <= 1, `${w} by ${h}, asked for 640 by 480`);
    expect(Math.abs(win.width - w * r) <= 2, `client ${win.width} px for ${w} at ${r}`);
    return `scale ${r}`;
  });
  await check('a click focuses a field and the pointer is a mouse', async () => {
    await forget();
    await click(60, 35);
    await eventually('focus', () => query('document.activeElement.id === "field"'));
    expect(await logged('pointer mouse 0'), 'no pointerdown of a mouse');
    expect(await logged('click field'), 'no click');
  });
  await check('characters of any script', async () => {
    const text = 'aZ 09 \u00E9\u00FC \u65E5\u672C \u{1F600}';
    await type(text);
    await eventually('the text', async () => (await value('field')) === text || value('field'));
  });
  await check('keys, their names and codes', async () => {
    await press('a', 'Control');
    await press('Delete');
    await forget();
    await press('q');
    await press('w', 'Shift');
    await press('Back');
    expect(await logged('keydown q KeyQ'), 'keydown of q');
    expect(await logged('keydown W KeyW'), 'keydown of shift w');
    expect(await logged('keyup Shift ShiftLeft'), 'keyup of shift ' + JSON.stringify(await query('log')));
    await eventually('the text', async () => (await value('field')) === 'q' || value('field'));
  });
  await check('undo and redo', async () => {
    await press('z', 'Control');
    const undone = await value('field');
    await press('y', 'Control');
    expect(undone !== 'q' && (await value('field')) === 'q', `after undo "${undone}"`);
  });
  await check('copy to the clipboard of Windows and paste from it', async () => {
    await press('a', 'Control');
    await press('c', 'Control');
    await eventually('the clipboard', async () => (await ps({ do: 'getclip' })) === 'q');
    await ps({ do: 'setclip', text: 'from outside \u00E9' });
    await press('a', 'Control');
    await press('v', 'Control');
    await eventually('the paste', async () => (await value('field')) === 'from outside \u00E9' || value('field'));
  });
  await check('Tab moves the focus', async () => {
    await press('Tab');
    await eventually('the next field', () => query('document.activeElement.id === "other"'));
  });
  await check('the caret of the system follows the text field', async () => {
    const caret = await ps({ do: 'caret', id: win.id });
    expect(caret.has, 'no caret');
    expect(Math.abs(caret.y - 60 * scale()) < 40 * scale(), `at ${caret.x},${caret.y}`);
  });
  await check('a password field takes keys', async () => {
    await click(60, 275);
    await type('s3cret');
    await eventually('the text', async () => (await value('secret')) === 's3cret');
  });
  await check('cursor kinds', async () => {
    const seen = [], sources = [];
    for (const [y, target, want] of [[35, 'field', 'ibeam'], [115, 'titled', 'hand'], [155, 'resize', 'ew'], [330, '', 'arrow']]) {
      await move(100, y);
      await eventually('mouse over ' + (target || 'background'), async () => {
        const [x, top, id] = await query('window.hovered || []');
        return Math.abs(x - 100) <= 1 && Math.abs(top - y) <= 1 && id === target || [x, top, id];
      });
      await rest(100);
      const got = await ps({ do: 'cursor', id: win.id });
      sources.push(got);
      if (got.split(' ')[0] !== want) seen.push(`${got} for ${want}`);
    }
    expect(seen.length === 0, seen.join(', '));
    return sources.join(', ');
  });
  await check('a tooltip shows after a moment and goes', async () => {
    await move(400, 330);
    await rest(300);
    const before = await count();
    await move(100, 115);
    await eventually('a second window', async () => (await count()) === before + 1);
    await move(400, 330);
    await eventually('it gone', async () => (await count()) === before);
  });
  await check('a context menu opens and Escape closes it', async () => {
    // The native renderer offers editing commands on a focused field.
    await click(60, 35);
    await eventually('field focus', () => query('document.activeElement.id === "field"'));
    const before = await count();
    await forget();
    await click(60, 35, true);
    await eventually('the menu', async () => (await count()) > before);
    await press('Escape');
    await eventually('it gone', async () => (await count()) === before);
    expect(await logged('contextmenu field'), 'no contextmenu event on the field');
  });
  await check('double click', async () => {
    await rest(700);
    await forget();
    await click(400, 330);
    await click(400, 330);
    await eventually('dblclick', () => logged('dblclick '));
  });
  await check('the wheel scrolls', async () => {
    await move(400, 330);
    await ps({ do: 'wheel', by: -360 });
    await eventually('a scroll', () => query('scrollY > 50'));
    await ps({ do: 'wheel', by: 3600 });
    await eventually('back at the top', () => query('scrollY === 0'));
  });
  await check('drag and drop in the page', async () => {
    await forget();
    await move(60, 195);
    await button(2);
    for (const y of [200, 210, 220, 228, 235]) {
      await move(80, y);
      await rest(80);
    }
    await button(4);
    await eventually('the drop', () => logged('drop carried'));
  });
  const finger = async (flags, x, y) => ps({ do: 'touch', flags, x: Math.round(win.x + x * scale()), y: Math.round(win.y + y * scale()) });
  const hold = async (x, y, ms) => ps({ do: 'rest', ms, x: Math.round(win.x + x * scale()), y: Math.round(win.y + y * scale()) });
  if (!own.touch) {
    results.push('skip  fingers: [test] this Windows refused InitializeTouchInjection');
  } else {
    await check('a finger taps a field', async () => {
      await forget();
      await finger(0x10006, 60, 75);
      await finger(0x40000, 60, 75);
      await eventually('focus', () => query('document.activeElement.id === "other"'));
      for (const entry of ['pointer touch 0', 'touchstart', 'touchend', 'click other']) expect(await logged(entry), `no ${entry}`);
    });
    await check('a finger pans the page', async () => {
      await forget();
      await finger(0x10006, 450, 400);
      for (let y = 380; y >= 200; y -= 20) {
        await finger(0x20006, 450, y);
        await rest(16);
      }
      await finger(0x40000, 450, 200);
      await eventually('a scroll', () => query('scrollY > 50'));
      expect(await logged('pointercancel'), 'no pointercancel');
      expect(!(await logged('click ')), 'a pan clicked');
      await rest(1500);
      await query('scrollTo(0, 0)');
    });
    await check('a finger that rests opens the context menu', async () => {
      await eventually('back at the top', () => query('scrollY === 0'));
      const before = await count();
      await forget();
      await finger(0x10006, 60, 35);
      await hold(60, 35, 900);
      await finger(0x40000, 60, 35);
      await eventually('the menu', async () => (await count()) > before);
      await press('Escape');
      await eventually('it gone', async () => (await count()) === before);
      expect(await logged('contextmenu field'), 'no contextmenu event on the field');
    });
    await check('a finger drags after resting on what can be dragged', async () => {
      await rest(500);
      await forget();
      await finger(0x10006, 60, 195);
      await hold(60, 195, 900);
      for (const y of [200, 210, 220, 228, 235]) {
        await finger(0x20006, 80, y);
        await rest(40);
      }
      await finger(0x40000, 80, 235);
      await eventually('the drop', () => logged('drop carried'));
    });
  }
  await check('resizing while the page animates', async () => {
    await refresh();
    const before = await query('window.frames_seen');
    for (let i = 0; i < 20; i++) await ps({ do: 'size', id: win.id, width: Math.round((500 + i * 20) * scale()), height: Math.round((420 + i * 8) * scale()) });
    await rest(500);
    await refresh();
    const [w, after] = await query('[innerWidth, window.frames_seen]');
    expect(Math.abs(w * scale() - win.width) <= 2, `innerWidth ${w} for ${win.width} px`);
    expect(after > before + 5, `${after - before} frames`);
    return `${after - before} frames meanwhile`;
  });
  await check('minimize and restore', async () => {
    await forget();
    try {
      await ps({ do: 'show', id: win.id, how: 6 });
      await eventually('hidden', () => logged('visibility hidden'));
    } finally {
      await ps({ do: 'show', id: win.id, how: 9 });
    }
    await eventually('visible', () => logged('visibility visible'));
  });
  await check('less motion follows the animations of Windows', async () => {
    const on = await ps({ do: 'animations' });
    const reduce = await query('matchMedia("(prefers-reduced-motion: reduce)").matches');
    expect(reduce === !on, `animations ${on ? 'on' : 'off'}, the page says reduce=${reduce}`);
    return `animations ${on ? 'on' : 'off'}`;
  });
} catch (e) {
  results.push(`FAIL  before or between checks: ${e instanceof TestError ? '[test]' : '[shell]'} ${e.message}`);
  console.log(results.at(-1));
} finally {
  if (clipboard) await ps({ do: 'setclip', text: clipboard }).catch(() => {});
  const failed = results.filter((r) => r.startsWith('FAIL')).length;
  const ours = results.filter((r) => r.startsWith('FAIL') && r.includes('[test]')).length;
  const passed = results.filter((r) => r.startsWith('ok')).length;
  const summary = `${passed} ok, ${failed - ours} failed by the shell, ${ours} by the test itself`;
  writeFileSync(report, `${results.join('\n')}\n${summary}\n`);
  console.log(`${summary}. Report: ${resolve(report)}`);
  shell.stdin.end();
  helper.stdin.end();
  await rest(2000);
  shell.kill();
  try {
    rmSync(dir, { recursive: true, force: true });
  } catch {
    // Windows may still hold a file of the shell.
  }
  process.exit(ours ? 2 : failed ? 1 : 0);
}
