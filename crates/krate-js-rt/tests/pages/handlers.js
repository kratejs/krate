// A library names an event by asking whether the element has its property.
const el = document.createElement('button');
console.log(['onclick', 'onmousedown', 'onkeydown', 'oninput'].map((n) => n in el).join(), el.onclick, 'oninput' in document);
el.addEventListener('click', () => console.log('listener'));
el.onclick = () => console.log('property');
document.body.appendChild(el);
el.click();
el.onclick = null;
el.click();
