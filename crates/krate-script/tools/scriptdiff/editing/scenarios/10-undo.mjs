// Undo and redo.
const INPUT = '<input id="a" value="one two"><input id="b" value="x"><textarea id="t" rows="4">first\nsecond</textarea>';
const Z = 'Control+z';
const Y = 'Control+y';
const SZ = 'Control+Shift+z';
const f = (name, steps, more = {}) => ({ name, html: INPUT, values: '#a,#b,#t', steps, ...more });
const ed = (name, html, steps, more = {}) => ({ name, html: `<div id="e" contenteditable>${html}</div>`, show: '#e', steps, ...more });
const end = ['key', 'End'];

export default [
  f('typing is one step', [['click', '#b'], end, ['type', 'abc'], ['key', Z], ['key', Y], ['key', Z], ['key', SZ]]),
  f('typing after moving the caret is another', [['click', '#b'], end, ['type', 'ab'], ['key', 'ArrowLeft'], ['type', 'cd'], ['key', Z], ['key', Z], ['key', Z], ['key', Y], ['key', Y]]),
  f('words are not steps of their own', [['click', '#b'], end, ['type', 'a b c'], ['key', Z]]),
  f('Backspace after typing', [['click', '#b'], end, ['type', 'abc'], ['key', 'Backspace', 'Backspace'], ['key', Z], ['key', Z], ['key', Y], ['key', Y]]),
  f('typing after Backspace', [['click', '#a'], end, ['key', 'Backspace', 'Backspace'], ['type', 'xy'], ['key', Z], ['key', Z], ['key', Y]]),
  f('Delete several times', [['click', '#a'], ['key', 'Home'], ['key', 'Delete', 'Delete', 'Delete'], ['key', Z], ['key', Y]]),
  f('Backspace then Delete', [['click', '#a'], ['key', 'Home', 'ArrowRight', 'ArrowRight'], ['key', 'Backspace'], ['key', 'Delete'], ['key', Z], ['key', Z]]),
  f('typing over a selection', [['click', '#a'], ['key', 'Home', 'Shift+End'], ['type', 'new'], ['key', Z], ['key', Y]]),
  f('deleting a selection', [['click', '#a'], ['key', 'Home', 'Control+Shift+ArrowRight'], ['key', 'Delete'], ['key', Z], ['key', Y]]),
  f('Control and Backspace', [['click', '#a'], end, ['key', 'Control+Backspace'], ['key', 'Control+Backspace'], ['key', Z], ['key', Z]]),
  f('cut and paste', [['click', '#a'], ['key', 'Home', 'Control+Shift+ArrowRight', 'Control+x'], end, ['key', 'Control+v'], ['key', Z], ['key', Z], ['key', Z], ['key', Y], ['key', Y]]),
  f('typing after a paste', [['click', '#a'], ['key', 'Control+a', 'Control+c'], end, ['type', '1'], ['key', 'Control+v'], ['type', '2'], ['key', Z], ['key', Z], ['key', Z]]),
  f('Enter in a textarea', [['click', '#t'], ['key', 'Control+End'], ['type', 'ab'], ['key', 'Enter'], ['type', 'cd'], ['key', Z], ['key', Y]]),
  f('redo is forgotten by typing', [['click', '#b'], end, ['type', 'ab'], ['key', Z], ['type', 'c'], ['key', Y], ['key', Z]]),
  f('two fields share one history', [['click', '#b'], end, ['type', 'ab'], ['click', '#a'], end, ['type', 'cd'], ['key', Z], ['key', Z], ['key', Y], ['key', Y]]),
  f('undo reaches the other field', [['click', '#b'], end, ['type', 'ab'], ['click', '#a'], ['key', Z]]),
  f('nothing to undo', [['click', '#b'], ['key', Z], ['key', Y]], { record: ['edit', 'keys'] }),
  f('a value set by a script', [['click', '#b'], end, ['type', 'ab'], ['eval', "b.value = 'script'"], ['key', Z], ['type', 'c'], ['key', Z], ['key', Z], ['key', Y]]),
  f('the same value set by a script', [['click', '#b'], end, ['type', 'ab'], ['eval', 'b.value = b.value'], ['key', Z]]),
  f('a value set in the input event', [['click', '#b'], end, ['type', 'ab'], ['key', Z], ['key', Y]], { script: "b.addEventListener('input', () => { b.value = b.value.toUpperCase(); });" }),
  f('setRangeText', [['click', '#a'], ['eval', "a.setRangeText('ZZ', 0, 3, 'end')"], ['key', Z]]),
  f('execCommand insertText', [['click', '#a'], ['key', 'Home', 'Control+Shift+ArrowRight'], ['eval', "document.execCommand('insertText', false, 'by hand ')"], ['key', Z], ['eval', "document.execCommand('redo')"], ['eval', "document.execCommand('undo')"]]),
  f('execCommand undo without a history', [['click', '#a'], ['eval', "[document.execCommand('undo'), document.queryCommandEnabled('undo'), document.queryCommandSupported('undo')]"]]),
  f('queryCommandEnabled', [['click', '#b'], end, ['type', 'a'], ['eval', "['undo','redo','copy','cut','paste','delete','insertText','selectAll'].map((c) => document.queryCommandEnabled(c))"], ['key', Z], ['eval', "['undo','redo'].map((c) => document.queryCommandEnabled(c))"]]),
  f('beforeinput prevents an undo', [['click', '#b'], end, ['type', 'ab'], ['eval', 'window.__stop = true'], ['key', Z], ['eval', 'window.__stop = false'], ['key', Z]], { script: "document.addEventListener('beforeinput', (e) => { if (window.__stop) e.preventDefault(); });" }),
  f('keydown prevents an undo', [['click', '#b'], end, ['type', 'ab'], ['key', Z]], { script: "document.addEventListener('keydown', (e) => { if (e.key === 'z') e.preventDefault(); });" }),
  f('a removed field', [['click', '#b'], end, ['type', 'ab'], ['eval', 'b.remove()'], ['click', '#a'], ['key', Z]]),
  f('execCommand delete and forwardDelete', [['click', '#a'], end, ['eval', "document.execCommand('delete')"], ['key', 'Home'], ['eval', "document.execCommand('forwardDelete')"], ['key', Z], ['key', Z]]),
  f('after losing and getting the focus', [['click', '#b'], end, ['type', 'a'], ['eval', 'b.blur()'], ['key', Z]]),
  f('typing goes on after a blur', [['click', '#b'], end, ['type', 'a'], ['eval', 'b.blur(); b.focus()'], ['type', 'b'], ['key', Z]]),

  ed('rich typing', '<p>hello</p>', [['click', ['#e', 5]], end, ['type', ' you'], ['key', Z], ['key', Y]]),
  ed('rich Enter', '<p>hello world</p>', [['click', ['#e', 5]], ['key', 'Home', 'ArrowRight', 'ArrowRight'], ['type', 'x'], ['key', 'Enter'], ['type', 'y'], ['key', Z], ['key', Y], ['key', Z]]),
  ed('rich Backspace joins', '<p id="p">one</p><p id="q">two</p>', [['click', ['#q', 1]], ['key', 'Home'], ['key', 'Backspace'], ['key', Z], ['key', Y]]),
  ed('rich delete across blocks', '<p id="p">one</p><p id="q">two</p><p id="r">three</p>', [['click', ['#p', 1]], ['eval', 'getSelection().setBaseAndExtent(p.firstChild, 1, r.firstChild, 2)'], ['key', 'Backspace'], ['key', Z], ['key', Y]]),
  ed('rich bold', '<p id="p">one two</p>', [['click', ['#p', 1]], ['eval', 'getSelection().setBaseAndExtent(p.firstChild, 0, p.firstChild, 3)'], ['eval', "document.execCommand('bold')"], ['key', Z], ['key', Y]]),
  ed('rich and a field', '<p id="p">one</p>', [['click', ['#p', 1]], end, ['type', 'x'], ['click', '#f'], ['type', 'y'], ['key', Z], ['key', Z]], { html: '<div id="e" contenteditable><p id="p">one</p></div><input id="f">', values: '#f' }),
];
