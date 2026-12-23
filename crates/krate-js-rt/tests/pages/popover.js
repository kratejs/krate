const box = document.createElement('div');
box.innerHTML = '<button id="b" popovertarget="a">open</button><div id="a" popover>outer <div id="c" popover>inner</div><button id="x" popovertarget="a" popovertargetaction="hide">x</button></div><div id="m" popover="manual">manual</div>';
document.body.appendChild(box);
const [b, a, c, m, x] = ['b', 'a', 'c', 'm', 'x'].map((id) => document.getElementById(id));
const heard = [];
for (const el of [a, c, m]) {
  el.addEventListener('beforetoggle', (e) => heard.push('before ' + el.id + ' ' + e.newState));
  el.addEventListener('toggle', (e) => heard.push('toggle ' + el.id + ' ' + e.oldState + '>' + e.newState));
}
const open = () => [a, c, m].filter((el) => el.matches(':popover-open')).map((el) => el.id).join('');
console.log(a.popover, c.popover, m.popover, b.popover);
b.click();
console.log(open());
c.showPopover();
m.showPopover();
console.log(open());
x.click();
console.log(open());
console.log(a.togglePopover(), open(), a.togglePopover(), open());
a.showPopover();
c.showPopover();
a.hidePopover();
console.log(open());
m.popover = 'auto';
console.log(m.popover, open() === '');
try { b.showPopover(); } catch (e) { console.log(e.name); }
setTimeout(() => console.log(heard.join(' | ')), 50);
