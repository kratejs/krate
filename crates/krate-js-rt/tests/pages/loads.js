// Links and scripts that a script makes: `load` when the file is there, `error` when not.
const heard = (el, name) => {
  el.addEventListener('load', () => console.log(name, 'load', el.isConnected));
  el.addEventListener('error', () => console.log(name, 'error', el.isConnected));
  return el;
};
const link = (rel, href, name) => {
  const l = heard(document.createElement('link'), name);
  l.rel = rel;
  l.href = href;
  return l;
};
(async () => {
  const rest = () => new Promise((ok) => setTimeout(ok, 30));
  const there = link('modulepreload', 'data.json', 'there');
  await rest();
  console.log('not in the document yet');
  document.head.appendChild(there);
  console.log('put in');
  await rest();
  for (const l of [link('preload', 'gone.js', 'gone'), link('stylesheet', 'data.json', 'sheet'), link('icon', 'data.json', 'icon')]) document.head.appendChild(l);
  await rest();
  // Put in first, given its address later; and another address after that.
  const late = heard(document.createElement('link'), 'late');
  document.head.appendChild(late);
  late.rel = 'preload';
  late.setAttribute('href', 'data.json');
  await rest();
  late.href = 'nothing.json';
  await rest();
  document.head.appendChild(document.importNode(there, true));
  const s = heard(document.createElement('script'), 'script');
  s.src = 'nothing.js';
  document.body.appendChild(s);
  const data = document.createElement('script');
  data.type = 'application/json';
  data.textContent = '{"a": 1}';
  document.body.appendChild(data);
  await rest();
  console.log(document.currentScript, data.isConnected);
  // A provider writes the source of a function into a script it creates.
  // Inspect the text before connecting the element to the document.
  var set = value => { /* keep */ document.title = value; };
  const inline = document.createElement('script');
  inline.textContent = `(${set.toString()})("dark")`;
  console.log(inline.textContent);
  set.toString = () => 'override';
  console.log(set.toString(), Array.isArray.toString().includes('[native code]'));
})();
