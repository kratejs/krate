// What the user does, heard by a compiled page. The renderer's test of the
// same name has the elements, among them a popover, and drives them.
const say = (id, text) => {
  document.getElementById(id).textContent += text + ';';
};
for (const id of ['pop', 'inner']) {
  document.getElementById(id).addEventListener('toggle', (e) => say('toggles', id + ' ' + e.newState));
}
for (const input of document.querySelectorAll('input[type=file]')) {
  input.addEventListener('input', () => say('chosen', 'input ' + input.id));
  input.addEventListener('change', async () => {
    const files = [...input.files];
    const texts = await Promise.all(files.map((f) => f.text()));
    say('chosen', input.id + ' ' + files.map((f, i) => f.name + '=' + texts[i]).join(','));
  });
}
document.getElementById('pick').addEventListener('click', () => document.getElementById('one').click());
new MutationObserver((records) => {
  for (const r of records) {
    say('records', r.type + ' ' + r.target.nodeName + (r.type === 'characterData' ? ' ' + r.target.data : ''));
  }
}).observe(document.getElementById('editor'), { subtree: true, childList: true, characterData: true });
