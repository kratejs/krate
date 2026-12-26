// What the user does, heard by a compiled page. The renderer's test of the
// same name has the elements, among them a popover, and drives them.
const say = (id, text) => {
  document.getElementById(id).textContent += text + ';';
};
const visibility = () => document.visibilityState + ' ' + document.hidden;
say('visibility', visibility());
document.addEventListener('visibilitychange', (e) => {
  if (e.target === document && e.isTrusted && e.bubbles && !e.cancelable) say('visibility', visibility());
});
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
const by = (id) => document.getElementById(id);
const fill = (button, field, value) =>
  by(button)?.addEventListener('click', () => {
    by(field).focus();
    if (value !== undefined) by(field).value = value;
  });
fill('fill', 'filled', 'a');
fill('into', 'typed');
fill('prefill', 'prefilled', 'zz');
by('masked')?.addEventListener('input', (e) => (e.target.value = 'M' + e.target.value.replace(/M/g, '')));
by('again')?.addEventListener('input', (e) => (e.target.value = String(e.target.value)));
for (const input of document.querySelectorAll('input:not([type=file])')) {
  input.addEventListener('change', () => say('changes', input.id + ' ' + input.value));
}
by('twice')?.addEventListener('mousedown', (e) => say('presses', e.detail));
new MutationObserver((records) => {
  for (const r of records) {
    say('records', r.type + ' ' + r.target.nodeName + (r.type === 'characterData' ? ' ' + r.target.data : ''));
  }
}).observe(document.getElementById('editor'), { subtree: true, childList: true, characterData: true });
