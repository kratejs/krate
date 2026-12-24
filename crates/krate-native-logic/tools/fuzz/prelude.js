// What every program uses: a log that writes values the same way everywhere,
// and values that say when they are touched.
var lines = 0;
var LOG = (...parts) => {
  if (++lines > 1500) return;
  console.log(parts.map((p) => (typeof p === 'string' ? p : show(p))).join(' '));
};
var show = (v, depth = 0) => {
  if (typeof v === 'number') return Object.is(v, -0) ? '-0' : '' + v;
  // Halves of surrogate pairs do not survive the way out on either side alike.
  if (typeof v === 'string') return JSON.stringify(v).replace(/\\ud[89a-f][0-9a-f]{2}|[\ud800-\udfff]/g, '?');
  if (typeof v === 'bigint') return v + 'n';
  if (typeof v === 'symbol') return v.toString();
  if (typeof v === 'function') return 'fn';
  if (v === null || v === undefined || typeof v === 'boolean') return '' + v;
  if (depth > 2) return '...';
  if (v instanceof Error) return 'Error:' + v.constructor.name;
  if (Array.isArray(v)) {
    const out = [];
    for (let i = 0; i < v.length && i < 20; i++) out.push(i in v ? show(v[i], depth + 1) : '_');
    return '[' + out.join(',') + (v.length > 20 ? ',+' + v.length : '') + ']';
  }
  if (v instanceof Map) return 'Map[' + [...v].slice(0, 12).map((e) => show(e, depth + 1)).join() + ']';
  if (v instanceof Set) return 'Set[' + [...v].slice(0, 12).map((e) => show(e, depth + 1)).join() + ']';
  if (ArrayBuffer.isView(v) && !(v instanceof DataView)) return v.constructor.name + '[' + Array.from(v).slice(0, 16).map((e) => show(e, 1)).join() + ']';
  if (v instanceof Date) return 'Date(' + v.getTime() + ')';
  if (v instanceof RegExp) return String(v) + '@' + v.lastIndex;
  const keys = Object.keys(v).slice(0, 14);
  return '{' + keys.map((k) => k + ':' + show(v[k], depth + 1)).join(',') + '}';
};
var T = (tag, v) => { LOG('t', tag); return v; };
var box = (tag, n) => ({
  valueOf() { LOG('valueOf', tag); return n; },
  toString() { LOG('toString', tag); return 's' + n; },
});
var spy = (tag, target) => new Proxy(target, {
  get(t, k, r) { if (typeof k !== 'symbol') LOG('get', tag, k); return Reflect.get(t, k, r); },
  set(t, k, v, r) { LOG('set', tag, String(k)); return Reflect.set(t, k, v, r); },
  has(t, k) { LOG('has', tag, String(k)); return Reflect.has(t, k); },
  deleteProperty(t, k) { LOG('delete', tag, String(k)); return Reflect.deleteProperty(t, k); },
  ownKeys(t) { LOG('keys', tag); return Reflect.ownKeys(t); },
});
var acc = (tag, x) => {
  let held = x;
  return {
    get x() { LOG('getx', tag); return held; },
    set x(v) { LOG('setx', tag, v); held = v; },
    y: x,
    m(a, b) { LOG('m', tag, a, b, held); return this === undefined ? 0 : a; },
  };
};
var caught = (e) => LOG('caught', e instanceof Error ? e.constructor.name : show(e));
// What libraries ask for and neither side has; ASCII is all the drivers pass.
if (typeof TextEncoder === 'undefined') globalThis.TextEncoder = class { encode(s) { return Uint8Array.from(s, (c) => c.charCodeAt(0)); } };
if (typeof TextDecoder === 'undefined') globalThis.TextDecoder = class { decode(b) { let s = ''; for (const x of new Uint8Array(b.buffer ?? b, b.byteOffset ?? 0, b.byteLength)) s += String.fromCharCode(x); return s; } };
if (typeof atob === 'undefined') globalThis.atob = (s) => { const abc = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/'; let out = '', bits = 0, held = 0; for (const c of s.replace(/=+$/, '')) { held = ((held << 6) | abc.indexOf(c)) & 0xffffff; bits += 6; if (bits >= 8) out += String.fromCharCode((held >> (bits -= 8)) & 255); } return out; };
for (const [k, v] of Object.entries({ LOG, show, T, box, spy, acc, caught })) globalThis[k] = v;
globalThis.fresh = () => { lines = 0; };
