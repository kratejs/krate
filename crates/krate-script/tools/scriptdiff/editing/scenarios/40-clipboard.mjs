// The clipboard.
const V = 'Control+v';
const C = 'Control+c';
const H = '<p id="a">Some <b id="b">bold</b> text</p><input id="f" value="field"><textarea id="t"></textarea><div id="e" contenteditable><p id="p">edit</p></div>';
const s = (name, steps, more = {}) => ({ name, html: H, values: '#f,#t', show: '#e', record: ['clip', 'edit'], steps, ...more });
const sel = (code) => ['eval', `getSelection().${code}`];
const read = ['eval', 'navigator.clipboard.readText()'];
const kinds = ['eval', 'navigator.clipboard.read().then((l) => l.map((i) => [...i.types]))'];

export default [
  s('copying a selection', [sel('setBaseAndExtent(a.firstChild, 2, b.firstChild, 3)'), ['key', C], read, ['click', '#t'], ['key', V]]),
  s('copying nothing', [['eval', "navigator.clipboard.writeText('before')"], ['click', ['#a', 2]], ['key', C], read]),
  s('copying in a field', [['click', '#f'], ['key', 'Control+a', C], read, ['key', 'Control+x'], read]),
  s('cutting nothing', [['eval', "navigator.clipboard.writeText('before')"], ['click', '#f'], ['key', 'Control+x'], read]),
  s('cutting from the page', [['eval', "navigator.clipboard.writeText('before')"], sel('selectAllChildren(a)'), ['key', 'Control+x'], read, ['eval', 'a.innerHTML']]),
  s('a copy with other data', [sel('selectAllChildren(a)'), ['key', C], read, ['eval', 'navigator.clipboard.read().then((l) => l[0].getType("text/html")).then((b) => b.text())']], { script: "document.addEventListener('copy', (e) => { e.clipboardData.setData('text/plain', 'mine'); e.clipboardData.setData('text/html', '<i>mine</i>'); e.preventDefault(); });" }),
  s('a copy with other data that is not prevented', [sel('selectAllChildren(a)'), ['key', C], read], { script: "document.addEventListener('copy', (e) => { e.clipboardData.setData('text/plain', 'mine'); });" }),
  s('a copy event without a selection', [['key', C], read], { script: "document.addEventListener('copy', (e) => { e.clipboardData.setData('text/plain', 'mine'); e.preventDefault(); });" }),
  s('a prevented copy', [['eval', "navigator.clipboard.writeText('before')"], sel('selectAllChildren(a)'), ['key', C], read], { script: "document.addEventListener('copy', (e) => e.preventDefault());" }),
  s('a prevented cut', [['click', '#f'], ['key', 'Control+a', 'Control+x'], read], { script: "document.addEventListener('cut', (e) => { e.clipboardData.setData('text/plain', 'cut by hand'); e.preventDefault(); });" }),
  s('the data of a paste', [['eval', "navigator.clipboard.writeText('from outside')"], ['click', '#f'], ['key', V]], { script: "document.addEventListener('paste', (e) => { __note(e.clipboardData.getData('text/plain')); __note(e.clipboardData.getData('text')); __note(e.clipboardData.items.length); __note(e.clipboardData.files.length); e.clipboardData.setData('text/plain', 'x'); __note(e.clipboardData.getData('text/plain')); });" }),
  s('a prevented paste', [['eval', "navigator.clipboard.writeText('no')"], ['click', '#f'], ['key', V]], { script: "document.addEventListener('paste', (e) => e.preventDefault());" }),
  s('a paste with nothing focused', [['eval', "navigator.clipboard.writeText('x')"], ['key', V]]),
  s('a paste with line breaks into a field', [['eval', "navigator.clipboard.writeText('a\\nb\\r\\nc')"], ['click', '#f'], ['key', 'End', V], ['click', '#t'], ['key', V]]),
  s('rich to rich', [sel('selectAllChildren(a)'), ['key', C], ['eval', 'e.focus(); getSelection().collapse(p.firstChild, 2)'], ['key', V], ['key', 'Control+z']], { css: '' }),
  s('rich to plain', [sel('selectAllChildren(a)'), ['key', C], ['eval', 'e.focus(); getSelection().collapse(p.firstChild, 2)'], ['key', 'Control+Shift+v']]),
  s('HTML of another program', [['eval', `navigator.clipboard.write([new ClipboardItem({ 'text/html': new Blob(['<p>x <b>y</b></p><p onclick="z()">w<script>1</script></p>'], { type: 'text/html' }), 'text/plain': new Blob(['x y w'], { type: 'text/plain' }) })])`], ['eval', 'e.focus(); getSelection().collapse(p.firstChild, 4)'], ['key', V]]),
  s('text of several lines to rich', [['eval', "navigator.clipboard.writeText('one\\ntwo')"], ['eval', 'e.focus(); getSelection().collapse(p.firstChild, 2)'], ['key', V]]),
  s('paste over a selection', [['eval', "navigator.clipboard.writeText('X')"], ['click', '#f'], ['key', 'Home', 'Shift+ArrowRight', 'Shift+ArrowRight', V], ['key', 'Control+z']]),
  s('beforeinput of a paste', [['eval', "navigator.clipboard.writeText('no')"], ['click', '#f'], ['key', V], ['eval', 'e.focus()'], ['key', V]], { script: "document.addEventListener('beforeinput', (e) => { if (e.dataTransfer) __note(e.dataTransfer.getData('text/plain')); e.preventDefault(); });" }),
  s('write and read items', [['eval', "navigator.clipboard.write([new ClipboardItem({ 'text/plain': new Blob(['t'], { type: 'text/plain' }), 'text/html': '<b>h</b>' })])"], kinds, read]),
  s('an image', [['eval', `const b = Uint8Array.from(atob('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg=='), (c) => c.charCodeAt(0)); return navigator.clipboard.write([new ClipboardItem({ 'image/png': new Blob([b], { type: 'image/png' }) })])`], kinds, ['click', '#t'], ['key', V]], { script: "document.addEventListener('paste', (e) => { __note([...e.clipboardData.items].map((i) => i.kind + ' ' + i.type)); __note([...e.clipboardData.files].map((f) => f.name + ' ' + f.type + ' ' + (f.size > 0))); });" }),
  s('execCommand copy', [sel('selectAllChildren(b)'), ['eval', "document.execCommand('copy')"], read, ['eval', 'f.select(); return document.execCommand("cut")'], read]),
  s('a copy event made by a script', [['eval', "document.dispatchEvent(new ClipboardEvent('paste', { bubbles: true, clipboardData: new DataTransfer() }))"], ['eval', "const d = new DataTransfer(); d.setData('text/plain', 'a'); d.setData('text/x-own', 'b'); d.setData('Text', 'c'); return [[...d.types], d.getData('text'), d.items.length, d.items[1].kind, d.items[1].type, d.dropEffect, d.effectAllowed, d.getData('nothing')]"]]),
  s('DataTransfer items', [['eval', "const d = new DataTransfer(); d.items.add(new File(['abc'], 'n.txt', { type: 'text/plain' })); d.items.add('str', 'text/plain'); return [d.files.length, d.files[0].name, [...d.types], d.items.length]"], ['eval', "const d = new DataTransfer(); d.setData('url', 'https://a.test/'); d.clearData('text/plain'); d.dropEffect = 'copy'; d.effectAllowed = 'bad'; return [[...d.types], d.dropEffect, d.effectAllowed, d.getData('URL')]"]]),
  s('blocks as text', [['eval', 'getSelection().selectAllChildren(document.body); return getSelection().toString()'], ['key', C], read], { html: '<h1>Title</h1><p>one<br>two</p><ul><li>a</li><li>b</li></ul><table><tr><td>1</td><td>2</td></tr><tr><td>3</td><td>4</td></tr></table><pre>x\n  y</pre>', values: undefined, show: undefined }),
];
