// The shape of the DOM, one line per member: run on the script engine and
// compiled, and compared (krate-native-renderer, tests/it/surface.rs).
const language = new Set(('Object Function Array Number Boolean String Symbol Date RegExp Math JSON Promise ' +
  'Map Set WeakMap WeakSet WeakRef FinalizationRegistry BigInt Proxy Reflect Iterator ArrayBuffer SharedArrayBuffer ' +
  'DataView Atomics Error EvalError RangeError ReferenceError SyntaxError TypeError URIError AggregateError ' +
  'InternalError SuppressedError Int8Array Uint8Array Uint8ClampedArray Int16Array Uint16Array Int32Array ' +
  'Uint32Array Float16Array Float32Array Float64Array BigInt64Array BigUint64Array DisposableStack ' +
  'AsyncDisposableStack globalThis Infinity NaN undefined parseInt parseFloat isNaN isFinite eval ' +
  'encodeURI encodeURIComponent decodeURI decodeURIComponent escape unescape').split(' '));
const out = [];
const hidden = (name) => typeof name !== 'string' || name.startsWith('_') || name === 'constructor';
const kind = (d) => {
  if (!('value' in d)) return d.set ? 'accessor' : 'readonly';
  if (typeof d.value === 'function') return 'method';
  return d.writable ? 'data' : 'constant';
};
// A handler is a slot of the object in one and an accessor in the other.
const named = (name, d) => (/^on[a-zA-Z]/.test(name) && d.value === null) || (/^on[a-zA-Z]/.test(name) && d.set) ? 'handler' : kind(d);
const members = (label, object, skip) => {
  for (const name of Object.getOwnPropertyNames(object)) {
    if (hidden(name) || (skip && skip.includes(name))) continue;
    out.push(label + ' ' + name + ' ' + named(name, Object.getOwnPropertyDescriptor(object, name)));
  }
};
const isClass = (name, value) =>
  typeof value === 'function' && name[0] >= 'A' && name[0] <= 'Z' && !language.has(name) && value.prototype !== undefined;
for (const name of Object.getOwnPropertyNames(globalThis)) {
  if (hidden(name) || language.has(name)) continue;
  const d = Object.getOwnPropertyDescriptor(globalThis, name);
  const value = globalThis[name];
  out.push('window ' + name + ' ' + (typeof value === 'function' ? 'method' : 'value' in d ? 'data' : kind(d)));
  if (!isClass(name, value)) continue;
  const up = Object.getPrototypeOf(value.prototype);
  out.push('class ' + name + ' ' + (up === null || up === Object.prototype ? '-' : up.constructor.name));
  members(name, value.prototype);
  members(name + '.static', value, ['length', 'name', 'prototype']);
}
// What the page's objects are, and what they have of their own.
for (const [label, object] of [
  ['document', document], ['location', location], ['history', history], ['navigator', navigator],
  ['performance', performance], ['CSS', globalThis.CSS], ['crypto', globalThis.crypto], ['screen', globalThis.screen],
]) {
  if (object === undefined) continue;
  const chain = [];
  for (let p = Object.getPrototypeOf(object); p !== null && p !== Object.prototype; p = Object.getPrototypeOf(p)) {
    chain.push(p.constructor.name);
  }
  out.push(label + ' chain ' + (chain.join('<') || '-'));
  members(label + '.own', object);
}
// The class of each element, by its name.
const tags = ('a abbr address area article aside audio b base bdi bdo blockquote body br button canvas caption cite code ' +
  'col colgroup data datalist dd del details dfn dialog div dl dt em embed fieldset figcaption figure footer form ' +
  'h1 h2 h3 h4 h5 h6 head header hgroup hr html i iframe img input ins kbd label legend li link main map mark menu ' +
  'meta meter nav noscript object ol optgroup option output p picture pre progress q rp rt ruby s samp script ' +
  'search section select slot small source span strong style sub summary sup table tbody td template textarea ' +
  'tfoot th thead time title tr track u ul var video wbr zz x-y').split(' ');
for (const tag of tags) out.push('tag ' + tag + ' ' + document.createElement(tag).constructor.name);
for (const tag of 'svg g path rect circle text defs use line foreignObject'.split(' ')) {
  out.push('svg ' + tag + ' ' + document.createElementNS('http://www.w3.org/2000/svg', tag).constructor.name);
}
globalThis.__surface = out.join('\n');
console.log(out.join('\n'));
