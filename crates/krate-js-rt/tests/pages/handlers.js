// A library names an event by asking whether the element has its property.
const el = document.createElement('button');
console.log(['onclick', 'onmousedown', 'onkeydown', 'oninput'].map((n) => n in el).join(","), el.onclick, 'oninput' in document);
el.addEventListener('click', () => console.log('listener'));
el.onclick = () => console.log('property');
document.body.appendChild(el);
el.click();
el.onclick = null;
el.click();
// Events are told apart by their classes.
el.addEventListener('click', (e) => console.log([PointerEvent, MouseEvent, UIEvent, InputEvent, KeyboardEvent].map((c) => e instanceof c).join(",")));
el.click();
console.log(new InputEvent("input") instanceof InputEvent, new MouseEvent("click") instanceof PointerEvent, new KeyboardEvent("keydown").constructor === KeyboardEvent);
class Mine extends MouseEvent {}
console.log(new Mine("x") instanceof Mine, new Mine("x") instanceof MouseEvent, new PointerEvent("y") instanceof MouseEvent);
