// The "Copy page" button of the docs theme.
const form = document.createElement('form');
form.action = '/data.json';
form.innerHTML = '<button>Copy page</button>';
document.body.appendChild(form);
console.log(document.forms.length);
document.forms[0].addEventListener('submit', async (e) => {
  const clipboard = navigator.clipboard;
  if (!clipboard) return;
  e.preventDefault();
  const text = fetch(e.target.action).then((r) => {
    if (!r.ok) throw new Error(String(r.status));
    return r.text();
  });
  try {
    const item = new ClipboardItem({ 'text/plain': text.then((t) => new Blob([t], { type: 'text/plain' })) });
    await clipboard.write([item]).catch(async () => clipboard.writeText(await text));
    console.log('Page copied', (await clipboard.readText()).trim());
  } catch (x) {
    console.log('could not be copied', x.name);
  }
});
form.querySelector('button').click();
