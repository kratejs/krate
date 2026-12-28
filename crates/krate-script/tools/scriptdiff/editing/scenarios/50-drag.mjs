// Dragging inside a page.
const box = (id, more = '') => `<div id="${id}" class="k" ${more}>${id}</div>`;
const CSS = '.k{width:100px;height:60px;margin:10px;background:#ccc;float:left}';
const BOXES = `${box('s', 'draggable="true"')}${box('x')}${box('y')}`;
const START = "s.addEventListener('dragstart', (e) => { e.dataTransfer.setData('text/plain', 'data'); });";
const TAKE = "x.addEventListener('dragover', (e) => e.preventDefault()); x.addEventListener('drop', (e) => { e.preventDefault(); __note(e.dataTransfer.getData('text/plain')); });";
const g = (name, steps, more = {}) => ({ name, css: CSS, html: BOXES, record: ['drag', 'mouse'], quiet: true, steps, ...more });
const go = (to) => [['press', '#s'], ['move', to, 8], ['release']];

export default [
  g('a drop that is taken', go('#x'), { script: START + TAKE }),
  g('a drop that nobody takes', go('#y'), { script: START + TAKE }),
  g('without data', go('#x'), { script: TAKE }),
  g('through one to another', [['press', '#s'], ['move', '#x', 8], ['move', '#y', 8], ['release']], { script: START + TAKE.replace(/\bx\b/g, 'y') }),
  g('prevented at the start', go('#x'), { script: "s.addEventListener('dragstart', (e) => e.preventDefault());" }),
  g('with Escape', [['press', '#s'], ['move', '#x', 8], ['key', 'Escape'], ['release']], { script: START + TAKE }),
  g('effects', go('#x'), { script: "s.addEventListener('dragstart', (e) => { e.dataTransfer.setData('text/plain', 'd'); e.dataTransfer.effectAllowed = 'move'; }); x.addEventListener('dragover', (e) => { e.dataTransfer.dropEffect = 'move'; e.preventDefault(); }); x.addEventListener('drop', (e) => e.preventDefault());" }),
  g('an effect that is not allowed', go('#x'), { script: "s.addEventListener('dragstart', (e) => { e.dataTransfer.setData('text/plain', 'd'); e.dataTransfer.effectAllowed = 'copy'; }); x.addEventListener('dragover', (e) => { e.dataTransfer.dropEffect = 'move'; e.preventDefault(); });" }),
  g('data is protected until the drop', go('#x'), { script: START + "x.addEventListener('dragover', (e) => { e.preventDefault(); __data = [e.dataTransfer.getData('text/plain'), e.dataTransfer.types.length, e.dataTransfer.items.length]; }); x.addEventListener('drop', (e) => __note(JSON.stringify(__data)));" }),
  g('dragenter alone takes it', go('#x'), { script: START + "x.addEventListener('dragenter', (e) => e.preventDefault());" }),
  g('a small move is a click', [['press', '#s'], ['move', [72, 62], 1], ['release']], { script: START }),
  g('an element inside', [['press', '#i'], ['move', '#x', 8], ['release']], { html: `<div id="s" class="k" draggable="true"><span id="i">inside</span></div>${box('x')}`, script: START + TAKE }),
  g('a link', go('#x'), { html: `<a id="s" href="https://a.test/page">a link</a>${box('x')}`, script: TAKE.replace("getData('text/plain')", "getData('text/uri-list')") }),
  g('a link that is not draggable', [['press', '#s'], ['move', '#x', 8], ['release']], { html: `<a id="s" draggable="false" href="https://a.test/page">a link</a>${box('x')}`, script: TAKE }),
  g('an image', go('#x'), { html: `<img id="s" src="data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7" width="50" height="50">${box('x')}`, script: TAKE }),
  g('selected text', [['eval', 'getSelection().selectAllChildren(s)'], ['press', ['#s', 3]], ['move', '#x', 8], ['release']], { html: `<p id="s">some words</p>${box('x')}`, script: TAKE }),
  g('selected text into a field', [['eval', 'getSelection().selectAllChildren(s)'], ['press', ['#s', 3]], ['move', '#f', 8], ['release'], ['key', 'Control+z']], { html: '<p id="s">some words</p><input id="f" value="ab">', record: ['drag', 'edit'] }),
  g('text inside a field', [['click', '#f'], ['key', 'Home', 'Shift+ArrowRight', 'Shift+ArrowRight', 'Shift+ArrowRight'], ['press', [30, 32]], ['move', [68, 32], 8], ['release'], ['key', 'Control+z']], { html: '<input id="f" value="one two three" style="width:300px">', record: ['drag', 'edit'] }),
  g('text inside an editor', [['eval', 'e.focus(); getSelection().setBaseAndExtent(p.firstChild, 0, p.firstChild, 4)'], ['press', ['#p', 1]], ['move', ['#q', 3], 8], ['release'], ['key', 'Control+z']], { html: '<div id="e" contenteditable><p id="p">one two</p><p id="q">three</p></div>', show: '#e', record: ['drag', 'edit'] }),
  g('an editor with Control', [['eval', 'e.focus(); getSelection().setBaseAndExtent(p.firstChild, 0, p.firstChild, 4)'], ['press', ['#p', 1]], ['move', ['#q', 3], 8, 2], ['keydown', 'Control'], ['release', 2], ['keyup', 'Control']], { html: '<div id="e" contenteditable><p id="p">one two</p><p id="q">three</p></div>', show: '#e', record: ['drag', 'edit'] }),
  g('a selection with something draggable in it', [['eval', 'getSelection().selectAllChildren(document.body)'], ['press', '#s'], ['move', '#x', 8], ['release']], { script: TAKE }),
  g('setDragImage', go('#x'), { script: "s.addEventListener('dragstart', (e) => { e.dataTransfer.setData('text/plain', 'd'); e.dataTransfer.setDragImage(y, 5, 5); });" + TAKE }),
  g('the source is removed', go('#x'), { script: START + "x.addEventListener('dragover', (e) => e.preventDefault()); x.addEventListener('drop', (e) => { e.preventDefault(); s.remove(); });" }),
];
