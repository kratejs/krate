// Runs in the page, in both engines: the state a step is compared on.
// Returns an object; see README.md for what is normalized and why.
(() => {
  const VOID = new Set(['area', 'base', 'br', 'col', 'embed', 'hr', 'img', 'input', 'link', 'meta', 'source', 'track', 'wbr']);
  const esc = (s) => s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');
  const escAttr = (s) => s.replace(/&/g, '&amp;').replace(/"/g, '&quot;');
  const origin = location.origin;
  const out = [];
  const walk = (node) => {
    const t = node.nodeType;
    if (t === 3) {
      out.push(esc(node.data));
      return;
    }
    if (t === 8) {
      out.push(`<!--${node.data}-->`);
      return;
    }
    if (t !== 1) return;
    const tag = node.localName;
    // Chromium supports Speculation Rules and the native engine says it
    // does not, so the runtime adds this element in Chromium only.
    if (tag === 'script' && node.getAttribute('type') === 'speculationrules') return;
    const attrs = [];
    for (const a of node.attributes) attrs.push([a.name, a.value]);
    attrs.sort((x, y) => (x[0] < y[0] ? -1 : x[0] > y[0] ? 1 : 0));
    out.push(`<${tag}`);
    for (const [k, v] of attrs) out.push(` ${k}="${escAttr(v.split(origin).join('ORIGIN'))}"`);
    out.push('>');
    if (VOID.has(tag)) return;
    // The native parser reads the main document with scripting off, so
    // the content of noscript is elements there and text in a browser.
    if (tag === 'noscript') {
      out.push('</noscript>');
      return;
    }
    const from = tag === 'template' && node.content ? node.content : node;
    for (let c = from.firstChild; c !== null; c = c.nextSibling) walk(c);
    out.push(`</${tag}>`);
  };
  walk(document.documentElement);
  const all = [...document.querySelectorAll('*')].filter((el) => !(el.localName === 'script' && el.getAttribute('type') === 'speculationrules'));
  const controls = [];
  for (const el of document.querySelectorAll('input,textarea,select')) {
    const type = el.type;
    controls.push({
      at: all.indexOf(el),
      tag: el.localName,
      type,
      value: type === 'file' ? '' : el.value,
      checked: type === 'checkbox' || type === 'radio' ? el.checked : null,
    });
  }
  const active = document.activeElement;
  return {
    dom: out.join(''),
    controls,
    focus: active === null || active === document.body ? 'body' : `${active.localName}@${all.indexOf(active)}`,
    title: document.title,
    location: location.pathname + location.search + location.hash,
    scroll: [Math.round(window.scrollX), Math.round(window.scrollY)],
  };
})()
