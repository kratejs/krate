// What libraries of controls stand on.
const box = document.createElement('div');
document.body.appendChild(box);
box.innerHTML = '<i>b</i>';
const i = box.firstChild;
const a = document.createElement('a');
console.log(i.insertAdjacentElement('beforebegin', a) === a, i.insertAdjacentElement('AfterEnd', document.createElement('u')).localName);
box.insertAdjacentHTML('afterbegin', '<s>s</s>t');
box.insertAdjacentHTML('beforeend', '<em></em>');
i.insertAdjacentText('beforeend', '!');
console.log(box.innerHTML);
console.log(a.compareDocumentPosition(i), i.compareDocumentPosition(a), box.compareDocumentPosition(i), Node.DOCUMENT_POSITION_FOLLOWING, box.ELEMENT_NODE);
console.log(document.defaultView === window, document.hidden, box.hasAttributes(), box.getAttributeNames().length, box.hasPointerCapture(1));
