const box = document.createElement('div');
box.setAttribute('contenteditable', 'true');
box.innerHTML = '<p id="p">one two three</p>';
document.body.appendChild(box);
const p = document.getElementById('p');
const heard = [];
for (const type of ['beforeinput', 'input', 'copy']) {
  box.addEventListener(type, (e) => {
    if (type === 'copy') {
      e.clipboardData.setData('text/plain', 'put by the page');
      e.clipboardData.setData('text/x-own', 'x');
      heard.push(type + ' ' + e.clipboardData.types.join(','));
      e.preventDefault();
    } else heard.push(type + ' ' + e.inputType + ' ' + e.data);
  });
}
document.addEventListener('selectionchange', () => heard.push('selectionchange ' + getSelection().toString()));
const range = document.createRange();
range.setStart(p.firstChild, 4);
range.setEnd(p.firstChild, 7);
console.log(range.toString(), range.collapsed, range.startOffset, range.endContainer === p.firstChild);
const s = window.getSelection();
s.removeAllRanges();
s.addRange(range);
console.log(s.rangeCount, s.toString(), s.anchorOffset, s.focusOffset, s.type);
box.focus();
s.removeAllRanges();
s.addRange(range);
p.firstChild.insertData(0, '>> ');
console.log(range.startOffset, range.toString());
console.log(document.execCommand('insertText', false, 'TWO'), p.textContent);
console.log(document.queryCommandSupported('bold'), document.queryCommandState('bold'));
s.selectAllChildren(p);
console.log(document.execCommand('bold'), box.innerHTML);
s.selectAllChildren(p);
console.log(document.execCommand('copy'));
navigator.clipboard.readText().then((t) => console.log('clipboard', t));
const fragment = range.cloneContents();
console.log(fragment.textContent.length);
const data = new DataTransfer();
data.setData('text/plain', 'a');
data.items.add('b', 'text/html');
data.items.add(new File(['bytes'], 'f.txt', { type: 'text/plain' }));
const file = data.files[0];
console.log(data.items.length, data.files.length, file.name, file.size);
file.text().then((t) => console.log('file', t));
console.log(data.types.join(','), data.items.length, data.files.length, data.getData('text/html'));
setTimeout(() => console.log(heard.join(' | ')), 50);
