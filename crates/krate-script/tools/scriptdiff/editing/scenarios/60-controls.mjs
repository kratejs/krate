// List boxes and the other controls of forms.
const OPTIONS = ['Alpha', 'Beta', 'Gamma', 'Delta', 'Epsilon', 'Zeta', 'Eta', 'Theta', 'Iota', 'Kappa'];
const opts = (n, extra = () => '') => OPTIONS.slice(0, n).map((o, i) => `<option id="o${i}" value="${i}" ${extra(i)}>${o}</option>`).join('');
const l = (name, attrs, steps, more = {}) => ({ name, html: `<form id="m"><select id="s" name="s" ${attrs}>${opts(more.n || 6, more.extra)}</select></form>`, values: '#s', record: ['edit'], steps, ...more });
const c = (name, html, steps, more = {}) => ({ name, html, values: 'input,textarea,select,output', record: ['edit', 'submit'], steps, ...more });
const o = (i) => `#o${i}`;

export default [
  l('one of a list', 'size="4"', [['click', o(1)], ['click', o(3)], ['click', o(3)], ['key', 'ArrowDown'], ['key', 'ArrowUp', 'ArrowUp'], ['key', 'Home'], ['key', 'End']]),
  l('several', 'multiple', [['click', o(1)], ['click', o(3), 2], ['click', o(1), 2], ['click', o(2), 2], ['click', o(0)]]),
  l('several with Shift', 'multiple size="6"', [['click', o(1)], ['click', o(4), 1], ['click', o(2), 1], ['click', o(0), 1], ['click', o(5), 2], ['click', o(3), 1]]),
  l('dragging', 'multiple size="6"', [['press', o(1)], ['move', o(4)], ['move', o(3)], ['release']]),
  l('dragging in one of a list', 'size="6"', [['press', o(1)], ['move', o(4)], ['release']]),
  l('keys with several', 'multiple size="6"', [['click', o(1)], ['key', 'ArrowDown'], ['key', 'Shift+ArrowDown'], ['key', 'Shift+ArrowDown'], ['key', 'Shift+ArrowUp'], ['key', 'Control+ArrowDown'], ['key', 'Control+ArrowDown'], ['key', ' '], ['key', 'Control+ '], ['key', 'Control+a'], ['key', 'ArrowUp'], ['key', 'Shift+End'], ['key', 'Shift+Home']]),
  l('typing', 'size="4"', [['click', o(0)], ['type', 'e'], ['wait', 1100], ['type', 'z'], ['wait', 1100], ['type', 'de']]),
  l('disabled options', 'multiple size="6"', [['click', o(1)], ['key', 'ArrowDown'], ['click', o(2)], ['key', 'Control+a'], ['click', o(1)], ['click', o(4), 1]], { extra: (i) => (i === 2 ? 'disabled' : '') }),
  l('a disabled list', 'multiple disabled', [['click', o(1)]]),
  l('the first focus', 'multiple size="6"', [['key', 'Tab'], ['key', 'ArrowDown'], ['key', 'ArrowDown']]),
  l('the first focus with a choice', 'multiple size="6"', [['key', 'Tab'], ['key', 'ArrowDown']], { extra: (i) => (i === 2 ? 'selected' : '') }),
  l('scrolling', 'size="3"', [['click', o(0)], ['key', 'ArrowDown', 'ArrowDown', 'ArrowDown', 'ArrowDown'], ['eval', '[s.scrollTop > 0, s.scrollHeight > s.clientHeight]'], ['key', 'PageUp'], ['key', 'PageDown']], { n: 10 }),
  l('members', 'multiple size="6"', [['eval', '[s.type, s.size, s.multiple, s.selectedIndex, s.selectedOptions.length, s.length, s.value]'], ['eval', 'o2.selected = true; o4.selected = true; return [s.selectedIndex, s.value, [...new FormData(m).getAll("s")]]'], ['eval', 's.value = "3"; return [...s.selectedOptions].map((x) => x.value)'], ['eval', 's.selectedIndex = -1; return s.selectedOptions.length'], ['eval', 's.multiple = false; return [s.type, s.value]']]),
  l('the sizes', 'multiple', [['eval', '[s.offsetHeight, o0.getBoundingClientRect().height, Math.abs(o1.getBoundingClientRect().top - o0.getBoundingClientRect().bottom) < 0.1]']]),
  l('events of the pointer', 'size="4"', [['click', o(1)], ['double', o(2)]], { record: ['edit', 'mouse', 'focus'] }),
  l('mousedown prevented', 'size="4"', [['click', o(1)]], { script: "s.addEventListener('mousedown', (e) => e.preventDefault());" }),
  l('groups', 'size="6"', [['click', '#o1'], ['key', 'ArrowDown'], ['click', '#g'], ['key', 'ArrowUp', 'ArrowUp']], { html: '<select id="s" size="6"><option id="o0">a</option><optgroup id="g" label="G"><option id="o1">b</option><option id="o2">c</option></optgroup><option id="o3">d</option></select>' }),

  c('number by key', '<input id="n" type="number" value="5" step="2" min="1" max="10">', [['click', '#n'], ['key', 'ArrowUp'], ['key', 'ArrowUp', 'ArrowUp', 'ArrowUp'], ['key', 'ArrowDown'], ['eval', 'n.blur()']]),
  c('number takes no letters', '<input id="n" type="number">', [['click', '#n'], ['type', 'a1b2'], ['type', '.5e'], ['eval', '[n.value, n.validity.badInput]'], ['key', 'Backspace'], ['eval', '[n.value, n.valueAsNumber]']]),
  c('number stepUp', '<input id="n" type="number" value="5" step="0.1" min="0" max="6">', [['eval', 'n.stepUp(3); return n.value'], ['eval', 'n.stepUp(100); return n.value'], ['eval', 'n.stepDown(1); return n.value'], ['eval', 'n.value = "abc"; return n.value'], ['eval', 'n.valueAsNumber = 2.5; return n.value'], ['eval', 'n.value = "99"; return [n.validity.rangeOverflow, n.checkValidity()]']]),
  c('range by key', '<input id="n" type="range" min="0" max="50" value="20" step="5">', [['key', 'Tab'], ['key', 'ArrowRight'], ['key', 'ArrowUp'], ['key', 'ArrowLeft'], ['key', 'ArrowDown'], ['key', 'PageUp'], ['key', 'PageDown'], ['key', 'End'], ['key', 'Home'], ['key', 'ArrowLeft']]),
  c('range by pointer', '<input id="n" type="range" min="0" max="100" value="20" style="width:200px;margin:0">', [['press', '#n'], ['move', [170, 30]], ['release'], ['eval', 'n.value > 60 && n.value < 85']], { values: undefined, record: ['change'] }),
  c('range values', '<input id="n" type="range" min="10" max="20">', [['eval', 'n.value'], ['eval', 'n.value = 100; return n.value'], ['eval', 'n.value = "x"; return n.value'], ['eval', 'n.step = 4; n.value = 13; return n.value']]),
  c('date values', '<input id="n" type="date" value="2026-03-05"><input id="t" type="time" value="10:20"><input id="k" type="color">', [['eval', '[n.value, n.valueAsNumber, n.valueAsDate.toISOString(), t.valueAsNumber]'], ['eval', 'n.value = "nonsense"; t.value = "25:00"; k.value = "red"; return [n.value, t.value, k.value]'], ['eval', 'n.value = "2026-02-28"; n.stepUp(); return n.value'], ['eval', 'n.valueAsDate = new Date(0); return n.value'], ['eval', 'k.value = "#ABCDEF"; return k.value'], ['eval', 't.value = "10:20"; t.stepUp(5); return t.value']]),
  c('date by key', '<input id="n" type="date" value="2026-03-05">', [['key', 'Tab'], ['key', 'ArrowUp'], ['key', 'ArrowRight'], ['key', 'ArrowUp'], ['key', 'ArrowRight'], ['key', 'ArrowDown'], ['type', '1999']]),
  c('maxlength', '<input id="n" maxlength="4" value="ab"><textarea id="t" maxlength="3"></textarea>', [['click', '#n'], ['key', 'End'], ['type', 'cdef'], ['eval', "navigator.clipboard.writeText('123456')"], ['key', 'Control+a', 'Control+v'], ['click', '#t'], ['key', 'Control+v'], ['eval', 'n.value = "abcdefgh"; return n.value']]),
  c('readonly', '<input id="n" readonly value="ab">', [['click', '#n'], ['type', 'x'], ['key', 'Backspace'], ['key', 'Control+a', 'Control+c'], ['key', 'Control+x'], ['key', 'Control+v']], { record: ['edit', 'clip'] }),
  c('files', '<input id="n" type="file" multiple>', [['eval', '[n.files.length, n.files instanceof FileList, n.value]'], ['eval', "const d = new DataTransfer(); d.items.add(new File(['x'], 'a.txt')); n.files = d.files; return [n.files.length, n.files[0].name, n.value]"], ['eval', 'n.value = ""; return n.files.length'], ['eval', 'try { n.value = "x"; } catch (e) { return e.name }']], { values: undefined }),
  c('reset', '<form id="m"><input id="n" value="a"><input id="k" type="checkbox" checked><select id="s"><option>1<option selected>2</select><button id="r" type="reset">r</button></form>', [['click', '#n'], ['key', 'End'], ['type', 'b'], ['click', '#k'], ['eval', 's.selectedIndex = 0'], ['click', '#r'], ['eval', '[n.value, k.checked, s.value]']]),
  c('checkbox with several states', '<input id="n" type="checkbox"><label id="l" for="n">label</label>', [['eval', 'n.indeterminate = true'], ['click', '#n'], ['eval', '[n.checked, n.indeterminate]'], ['click', '#l'], ['key', ' ']], { values: undefined, record: ['edit', 'mouse'] }),
  c('Enter submits', '<form id="m"><input id="n"><input id="k"><button id="b">go</button></form>', [['click', '#n'], ['type', 'a'], ['key', 'Enter']], { record: ['edit', 'submit', 'click', 'keys'], script: "m.addEventListener('submit', (e) => e.preventDefault());" }),
  c('datalist', '<input id="n" list="d"><datalist id="d"><option value="one"><option value="two"></datalist>', [['eval', '[n.list === d, d.options.length, getComputedStyle(d).display]'], ['click', '#n'], ['type', 'o']]),
  c('change comes when the field is left', '<input id="n"><input id="k">', [['click', '#n'], ['type', 'a'], ['key', 'Backspace'], ['click', '#k'], ['click', '#n'], ['type', 'b'], ['key', 'Tab']], { record: ['edit', 'focus'] }),
];
