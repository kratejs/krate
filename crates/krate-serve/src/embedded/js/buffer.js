// Buffer: a Uint8Array with Node's methods, as far as server code commonly
// uses them.
(function (G, K) {
  'use strict';
  const { utf8Encode, utf8Decode, bytesToB64, b64ToBytes } = K;
  const HEX = Array.from({ length: 256 }, (_, i) => (i < 16 ? '0' : '') + i.toString(16));
  const encodings = { utf8: 'utf8', 'utf-8': 'utf8', hex: 'hex', base64: 'base64', base64url: 'base64url', latin1: 'latin1', binary: 'latin1', ascii: 'latin1', utf16le: 'utf16le', 'utf-16le': 'utf16le', ucs2: 'utf16le', 'ucs-2': 'utf16le' };
  function encoding(e) {
    const known = encodings[String(e === undefined || e === null ? 'utf8' : e).toLowerCase()];
    if (!known) throw new TypeError('Unknown encoding: ' + e);
    return known;
  }
  function encode(s, e) {
    s = String(s);
    switch (encoding(e)) {
      case 'utf8': return utf8Encode(s);
      case 'base64':
      case 'base64url': return b64ToBytes(s.replace(/-/g, '+').replace(/_/g, '/').replace(/=.*$/s, ''));
      case 'hex': {
        const out = [];
        for (let i = 0; i + 1 < s.length; i += 2) {
          const pair = s.slice(i, i + 2);
          if (!/^[0-9a-fA-F]{2}$/.test(pair)) break;
          out.push(parseInt(pair, 16));
        }
        return Uint8Array.from(out);
      }
      case 'latin1': {
        const out = new Uint8Array(s.length);
        for (let i = 0; i < s.length; i++) out[i] = s.charCodeAt(i);
        return out;
      }
      default: {
        const out = new Uint8Array(s.length * 2);
        for (let i = 0; i < s.length; i++) { const c = s.charCodeAt(i); out[2 * i] = c; out[2 * i + 1] = c >> 8; }
        return out;
      }
    }
  }
  function units(codes) {
    let out = '';
    for (let i = 0; i < codes.length; i += 8192) out += String.fromCharCode.apply(null, codes.subarray(i, i + 8192));
    return out;
  }
  function decode(b, e) {
    switch (encoding(e)) {
      case 'utf8': return utf8Decode(b);
      case 'base64': return bytesToB64(b);
      case 'base64url': return bytesToB64(b).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
      case 'hex': { let s = ''; for (let i = 0; i < b.length; i++) s += HEX[b[i]]; return s; }
      case 'latin1': return units(b);
      default: {
        const out = new Uint16Array(b.length >> 1);
        for (let i = 0; i < out.length; i++) out[i] = b[2 * i] | (b[2 * i + 1] << 8);
        return units(out);
      }
    }
  }
  const view = (b) => new Buffer(b.buffer, b.byteOffset, b.length);

  class Buffer extends Uint8Array {
    static from(v, a, b) {
      if (typeof v === 'string') return view(encode(v, a));
      if (v instanceof ArrayBuffer || (typeof SharedArrayBuffer !== 'undefined' && v instanceof SharedArrayBuffer)) return new Buffer(v, a, b);
      if (v && v.type === 'Buffer' && Array.isArray(v.data)) v = v.data;
      if (v === null || typeof v !== 'object') throw new TypeError('The first argument must be of type string or an instance of Buffer, ArrayBuffer, or Array or an Array-like Object.');
      const out = new Buffer(v.length >>> 0);
      out.set(v);
      return out;
    }
    static of(...items) { return Buffer.from(items); }
    static alloc(n, fill, e) { const b = new Buffer(n); return fill === undefined || fill === 0 ? b : b.fill(fill, e); }
    static allocUnsafe(n) { return new Buffer(n); }
    static allocUnsafeSlow(n) { return new Buffer(n); }
    static isBuffer(v) { return v instanceof Buffer; }
    static isEncoding(e) { return String(e).toLowerCase() in encodings; }
    static byteLength(v, e) { return typeof v === 'string' ? encode(v, e).length : v.byteLength; }
    static concat(list, total) {
      if (total === undefined) total = list.reduce((n, b) => n + b.length, 0);
      const out = new Buffer(total);
      let at = 0;
      for (const b of list) {
        if (at >= total) break;
        out.set(at + b.length > total ? b.subarray(0, total - at) : b, at);
        at += b.length;
      }
      return out;
    }
    static compare(a, b) {
      const n = Math.min(a.length, b.length);
      for (let i = 0; i < n; i++) if (a[i] !== b[i]) return a[i] < b[i] ? -1 : 1;
      return Math.sign(a.length - b.length);
    }
    toString(e, start, end) { return decode(start === undefined && end === undefined ? this : this.subarray(start || 0, end), e); }
    toJSON() { return { type: 'Buffer', data: Array.from(this) }; }
    slice(start, end) { return this.subarray(start, end); }
    equals(b) { return this.length === b.length && Buffer.compare(this, b) === 0; }
    compare(b) { return Buffer.compare(this, b); }
    copy(target, at = 0, start = 0, end = this.length) {
      const part = this.subarray(start, Math.min(end, start + target.length - at));
      target.set(part, at);
      return part.length;
    }
    write(s, at, length, e) {
      if (typeof at === 'string') [e, at, length] = [at, 0, undefined];
      else if (typeof length === 'string') [e, length] = [length, undefined];
      at = at || 0;
      const b = encode(s, e), n = Math.min(b.length, this.length - at, length === undefined ? Infinity : length);
      this.set(b.subarray(0, n), at);
      return n;
    }
    fill(v, start, end, e) {
      if (typeof v === 'number') return super.fill(v, start, end);
      if (typeof start === 'string') [e, start, end] = [start, 0, undefined];
      const b = typeof v === 'string' ? encode(v, e) : v;
      if (b.length) for (let i = start || 0, n = end === undefined ? this.length : end, j = 0; i < n; i++) this[i] = b[j++ % b.length];
      return this;
    }
    indexOf(v, from = 0, e) {
      if (typeof v === 'number') return super.indexOf(v & 255, from);
      if (typeof from === 'string') [e, from] = [from, 0];
      const b = typeof v === 'string' ? encode(v, e) : v;
      outer: for (let i = from < 0 ? Math.max(0, this.length + from) : from; i + b.length <= this.length; i++) {
        for (let j = 0; j < b.length; j++) if (this[i + j] !== b[j]) continue outer;
        return i;
      }
      return -1;
    }
    includes(v, from, e) { return this.indexOf(v, from, e) !== -1; }
  }
  Buffer.poolSize = 8192;
  const dv = (b) => new DataView(b.buffer, b.byteOffset, b.byteLength);
  const numbers = { UInt8: ['Uint8', 1], Int8: ['Int8', 1], UInt16: ['Uint16', 2], Int16: ['Int16', 2], UInt32: ['Uint32', 4], Int32: ['Int32', 4], BigUInt64: ['BigUint64', 8], BigInt64: ['BigInt64', 8], Float: ['Float32', 4], Double: ['Float64', 8] };
  for (const [node, [js, size]] of Object.entries(numbers)) {
    for (const end of size === 1 ? [''] : ['LE', 'BE']) {
      const names = [node + end, (node + end).replace('UInt', 'Uint')];
      for (const n of new Set(names)) {
        Object.defineProperty(Buffer.prototype, 'read' + n, { value(at = 0) { return dv(this)['get' + js](at, end === 'LE'); }, writable: true, configurable: true });
        Object.defineProperty(Buffer.prototype, 'write' + n, { value(v, at = 0) { dv(this)['set' + js](at, v, end === 'LE'); return at + size; }, writable: true, configurable: true });
      }
    }
  }
  K.def('Buffer', Buffer);
  K.mods.buffer = { Buffer, encode, view };
})(globalThis, globalThis[Symbol.for('krate.web')]);
