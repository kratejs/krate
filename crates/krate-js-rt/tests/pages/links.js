// The tokens of `rel`, which the client router looks at for every link.
const a = document.createElement('a');
console.log(a.relList.length, a.relList.contains('external'), a.hasAttribute('rel'));
a.rel = 'external  nofollow external';
console.log(a.relList.length, a.relList.contains('external'), a.relList[1], [...a.relList].join('|'), a.relList.value);
a.relList.remove('external');
a.relList.toggle('me');
console.log(a.getAttribute('rel'), a.classList.length, document.createElement('p').relList);
a.className = 'one two';
console.log(a.classList.contains('two'), a.relList.contains('two'), a.outerHTML);
