// What a page does with the DOM, printed the same by the script engine and
// compiled (krate-native-renderer, tests/it/surface.rs).
const out = [];
const say = (...all) => out.push(all.map(String).join(' '));
const make = (tag, attributes) => {
  const el = document.body.appendChild(document.createElement(tag));
  for (const [name, value] of Object.entries(attributes || {})) el.setAttribute(name, value);
  return el;
};

const input = make('input', { type: 'checkbox', name: 'n' });
const link = make('a', { href: '/x?y=1#z', download: 'f.txt' });
const div = make('div', { class: 'a b', role: 'menu', 'data-x': '1' });
div.innerHTML = '<span class=c></span><span class="c d"></span>';
say(input instanceof HTMLInputElement, input instanceof HTMLElement, div instanceof HTMLDivElement);
say(div instanceof HTMLInputElement, link.pathname, link.search, link.hash, link.download);
say('value' in div, 'value' in input, 'href' in div, 'href' in link, 'onclick' in div, 'relatedTarget' in FocusEvent.prototype);
say(input.type, input.name, input.checked, div.role, div.ariaLabel);
const spans = div.getElementsByTagName('span');
const some = div.getElementsByClassName('c d');
say(spans.length, some.length, spans instanceof HTMLCollection, div.childNodes instanceof NodeList);
div.appendChild(document.createElement('span'));
say(spans.length, spans[2].localName, spans.item(5), [...spans.keys?.() ?? []].length);
say(div.attributes.length, div.attributes.getNamedItem('role').value, div.classList instanceof DOMTokenList);
say([...div.classList.entries()].join(';'), document.documentElement.getElementsByTagName('body').length);

const seen = (e) => say(e.type, e.constructor.name, e instanceof UIEvent, e.clientX, e.pageX, e.button,
  e.pointerId, e.pointerType, e.detail, e.key, e.code, e.repeat, e.keyCode, e.relatedTarget);
for (const type of ['one', 'two']) div.addEventListener(type, seen);
div.dispatchEvent(new MouseEvent('one', { clientX: 3 }));
div.dispatchEvent(new PointerEvent('two', { pointerId: 7, pointerType: 'pen', detail: 2 }));
div.dispatchEvent(new KeyboardEvent('one', { key: 'a', code: 'KeyA', repeat: true }));
say(new MouseEvent('x').clientX, new Event('x').composed, new CustomEvent('x', { detail: 4 }).detail);
const rect = div.getBoundingClientRect();
say(rect instanceof DOMRect, Object.keys(rect.toJSON()).length, DOMRect.fromRect({ x: 1, width: 2 }).right);
say(window instanceof Window, window.devicePixelRatio, window.pageYOffset, typeof window.scrollBy, typeof crypto.randomUUID());
say(document.fonts.size, typeof document.getElementsByName, document.compatMode, document.location === window.location);
globalThis.__surface = out.join('\n');
console.log(out.join('\n'));
