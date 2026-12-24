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
const blob = URL.createObjectURL(new Blob(['x'], { type: 'text/plain' }));
say(blob.slice(0, 5), blob.length > 40);
URL.revokeObjectURL(blob);
const named = document.createElement('div');
named.id = 'namedthing';
document.body.appendChild(named);
say(window.namedthing === named, 'namedthing' in window, typeof namedthing, typeof nothinghere);
// Exercise named window bindings and the missing global below.
// oxlint-disable-next-line eslint/no-undef
namedthing = 5;
// oxlint-disable-next-line eslint/no-undef
say(namedthing, window.namedthing);
named.remove();
const box = document.createElement('input');
box.type = 'checkbox';
box.id = 'labelled';
const tag = document.createElement('label');
tag.htmlFor = 'labelled';
const around = document.createElement('label');
const inside = document.createElement('input');
inside.type = 'checkbox';
around.append('wrap', inside);
document.body.append(box, tag, around);
tag.click();
around.click();
say(box.checked, inside.checked, document.activeElement === inside);
box.dispatchEvent(new Event('click'));
say(box.checked);
box.dispatchEvent(new MouseEvent('click'));
say(box.checked);
box.remove();
tag.remove();
around.remove();
say(new Date(2026, 0, 5, 9, 7).toLocaleString());
const held = document.body.appendChild(document.createElement('i'));
held.setPointerCapture(1);
say(held.hasPointerCapture(1), document.body.hasPointerCapture(1));
held.releasePointerCapture(1);
say(held.hasPointerCapture(1));
held.remove();
// oxlint-disable-next-line eslint/no-undef
try { nothinghere(); } catch (e) { say(e.name); }
const digits = [1, 9999999];
let at = digits.length, over = 0;
while (at) over = (digits[--at] = digits[at] + 5 + over) / 1e7 | 0;
const box2 = [0];
box2[0 + box2.push(7) - 2] = box2.length;
say(digits, over, box2);
const one = document.body.appendChild(document.createElement('input'));
const two = document.body.appendChild(document.createElement('input'));
const moved = [];
for (const type of ['focus', 'blur', 'focusin', 'focusout']) {
  const note = (e) => moved.push(type + (e.relatedTarget === one ? ' one' : e.relatedTarget === two ? ' two' : ' none'));
  one.addEventListener(type, note);
  two.addEventListener(type, note);
}
one.focus();
two.focus();
two.blur();
say(moved, 'ontouchstart' in window, 'ontouchstart' in document.body);
one.remove();
two.remove();
const half = Object.defineProperty({}, 'a', { configurable: true, get: () => 1 });
// The partial descriptor must retain the getter.
// oxlint-disable-next-line eslint/accessor-pairs
Object.defineProperty(half, 'a', { set: undefined });
say(half.a, document.createElement('template').content.childNodes.length);
say(document.fonts.size, typeof document.getElementsByName, document.compatMode, document.location === window.location);
div.addEventListener('touchmove', (e) => say(e.constructor.name, e instanceof UIEvent, e.touches.length, e.touches instanceof TouchList, e.changedTouches.item(0).clientX, e.targetTouches.item(3), e.shiftKey));
div.dispatchEvent(new TouchEvent('touchmove', { changedTouches: TouchList.of(new Touch({ identifier: 1, target: div, clientX: 4 })), shiftKey: true }));
// A page without shadow trees and custom elements says so.
const slot = document.createElement('slot');
slot.append('text');
document.body.append(slot);
say(document.body.getRootNode() === document, document.body.getRootNode() instanceof ShadowRoot, div.shadowRoot, div.assignedSlot, new Text('x').assignedSlot);
say(slot instanceof HTMLSlotElement, slot.assignedNodes().length, slot.assignedNodes({ flatten: true }).length, slot.assignedElements().length);
const pendingDefinition = customElements.whenDefined('a-b');
say('customElements' in window, customElements.get('a-b'), customElements.getName(HTMLElement), customElements.whenDefined('a-b') instanceof Promise, pendingDefinition === customElements.whenDefined('a-b'));
try { void new ShadowRoot(); } catch (e) { say(e.name, e.message); }
globalThis.__surface = out.join('\n');
console.log(out.join('\n'));
