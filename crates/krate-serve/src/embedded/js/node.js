// The built-in modules of Node that server code can import here. A module
// that is not in the list throws when it is loaded; the build refuses most
// code that would (krate-bundler, embedded.rs, has the same list).
(function (G, K) {
  'use strict';
  const native = K.native;
  const { Buffer, encode, view } = K.need('buffer');
  const bytes = (v, e) => (typeof v === 'string' ? encode(v, e) : K.toBytes(v) || Buffer.from(v));
  const fail = (what) => { throw new Error(K.KR_UNSUPPORTED + what + ' is not supported by the embedded API runtime; add export const runtime = "nodejs" to use it'); };
  const shims = G.__krateNodeShims;
  delete G.__krateNodeShims;

  // crypto
  function hashName(n) {
    const name = String(n).toLowerCase().replace('-', '');
    if (!/^sha(1|256|384|512)$/.test(name)) fail('The hash ' + n);
    return name;
  }
  class Hash {
    constructor(name, key) { this._n = hashName(name); this._k = key; this._p = []; }
    update(data, e) { this._p.push(bytes(data, e).slice()); return this; }
    copy() { const h = new Hash(this._n, this._k); h._p = this._p.slice(); return h; }
    digest(e) {
      const data = this._p.length === 1 ? this._p[0] : K.concatBytes(this._p);
      const out = Buffer.from(this._k ? native.hmac(this._n, this._k, data) : native.digest(this._n, data));
      return e && e !== 'buffer' ? out.toString(e) : out;
    }
  }
  // All of the text at once, when it ends: ring opens nothing unchecked.
  class Gcm {
    constructor(seal, name, key, iv) {
      if (!/^(id-)?aes-?(128|256)-gcm$/i.test(name)) fail('The cipher ' + name);
      this._s = seal; this._k = bytes(key); this._iv = bytes(iv); this._a = new Uint8Array(0); this._p = [];
      if (this._iv.length !== 12) fail('An IV of ' + this._iv.length + ' bytes');
    }
    setAAD(b) { this._a = bytes(b).slice(); return this; }
    setAuthTag(t) { this._t = bytes(t).slice(); return this; }
    getAuthTag() { if (!this._t) throw new Error('Invalid state for operation getAuthTag'); return view(this._t); }
    update(data, from, to) { this._p.push(bytes(data, from).slice()); return to ? '' : Buffer.alloc(0); }
    final(e) {
      if (!this._s) this._p.push(this._t || new Uint8Array(0));
      const out = native.aesGcm(this._s, this._k, this._iv, this._a, K.concatBytes(this._p));
      if (out === undefined) throw new Error('Unsupported state or unable to authenticate data');
      let b = Buffer.from(out);
      if (this._s) { this._t = Uint8Array.from(b.subarray(-16)); b = b.subarray(0, -16); }
      return e ? b.toString(e) : b;
    }
  }
  const later = (f, done) => { queueMicrotask(() => { let v; try { v = f(); } catch (e) { return done(e); } done(null, v); }); };
  const randomBytes = (n, done) => {
    if (done) return later(() => randomBytes(n), done);
    const b = Buffer.alloc(n);
    for (let i = 0; i < n; i += 65536) K.fillRandom(b.subarray(i, i + 65536));
    return b;
  };
  const pbkdf2Sync = (password, salt, rounds, n, hash) => Buffer.from(native.pbkdf2(hashName(hash), bytes(password), bytes(salt), rounds, n));
  const crypto = {
    createHash: (name) => new Hash(name),
    createHmac: (name, key) => new Hash(name, bytes(key).slice()),
    createCipheriv: (name, key, iv) => new Gcm(true, name, key, iv),
    createDecipheriv: (name, key, iv) => new Gcm(false, name, key, iv),
    getHashes: () => ['sha1', 'sha256', 'sha384', 'sha512'],
    hash: (name, data, e = 'hex') => new Hash(name).update(data).digest(e),
    hkdfSync: (hash, key, salt, info, n) => native.hkdf(hashName(hash), bytes(key), bytes(salt), bytes(info), n),
    pbkdf2Sync,
    pbkdf2: (p, s, r, n, h, done) => later(() => pbkdf2Sync(p, s, r, n, h), done),
    randomBytes,
    randomFillSync(b) { K.fillRandom(K.toBytes(b)); return b; },
    randomInt(min, max, done) {
      if (max === undefined || typeof max === 'function') [min, max, done] = [0, min, max];
      if (done) return later(() => crypto.randomInt(min, max), done);
      const span = max - min, limit = 2 ** 48 - (2 ** 48 % span);
      if (!(span > 0)) throw new RangeError('The value of "max" is out of range');
      for (;;) { const b = randomBytes(6), n = b.readUInt32BE(0) * 65536 + b.readUInt16BE(4); if (n < limit) return min + (n % span); }
    },
    randomUUID: () => G.crypto.randomUUID(),
    getRandomValues: (b) => G.crypto.getRandomValues(b),
    timingSafeEqual(a, b) {
      a = K.toBytes(a); b = K.toBytes(b);
      if (a.length !== b.length) throw new RangeError('Input buffers must have the same byte length');
      let d = 0;
      for (let i = 0; i < a.length; i++) d |= a[i] ^ b[i];
      return d === 0;
    },
    get webcrypto() { return G.crypto; },
    get subtle() { return G.crypto.subtle; },
  };

  // events
  class EventEmitter {
    _of(type) { const all = this._events || Object.defineProperty(this, '_events', { value: new Map(), writable: true })._events; return all.get(type) || (all.set(type, []), all.get(type)); }
    on(type, fn) { this._of(type).push({ fn }); return this; }
    prependListener(type, fn) { this._of(type).unshift({ fn }); return this; }
    once(type, fn) { this._of(type).push({ fn, once: true }); return this; }
    off(type, fn) { const l = this._of(type), i = l.findLastIndex((x) => x.fn === fn); if (i !== -1) l.splice(i, 1); return this; }
    removeAllListeners(type) { if (this._events) { if (type === undefined) this._events.clear(); else this._events.delete(type); } return this; }
    emit(type, ...args) {
      const list = this._of(type).slice();
      if (!list.length) { if (type === 'error') throw args[0]; return false; }
      for (const l of list) { if (l.once) this.off(type, l.fn); Reflect.apply(l.fn, this, args); }
      return true;
    }
    listeners(type) { return this._of(type).map((l) => l.fn); }
    listenerCount(type) { return this._of(type).length; }
    eventNames() { return this._events ? [...this._events].filter(([, l]) => l.length).map(([n]) => n) : []; }
    setMaxListeners() { return this; }
    getMaxListeners() { return 0; }
  }
  EventEmitter.prototype.addListener = EventEmitter.prototype.on;
  EventEmitter.prototype.removeListener = EventEmitter.prototype.off;
  EventEmitter.once = (on, type) => new Promise((ok, bad) => { on.once(type, (...a) => ok(a)); if (type !== 'error') on.once('error', bad); });
  EventEmitter.EventEmitter = EventEmitter;
  EventEmitter.defaultMaxListeners = 10;

  // util
  K.need('console');
  const inspect = (v) => (typeof v === 'string' ? "'" + v + "'" : K.format(v));
  inspect.custom = Symbol.for('nodejs.util.inspect.custom');
  const format = (f, ...args) => {
    let out = typeof f === 'string' ? f.replace(/%[sdifjoOc%]/g, (m) => {
      if (m === '%%') return '%';
      if (!args.length) return m;
      const v = args.shift();
      return m === '%s' ? String(v) : m === '%d' ? String(Number(v)) : m === '%i' ? String(parseInt(v, 10)) : m === '%f' ? String(parseFloat(v)) : m === '%j' ? JSON.stringify(v) : m === '%c' ? '' : inspect(v);
    }) : K.format(f);
    for (const a of args) out += ' ' + K.format(a);
    return out;
  };
  const tag = (name) => (v) => Object.prototype.toString.call(v) === '[object ' + name + ']';
  const promisify = (fn) => (...args) => new Promise((ok, bad) => fn(...args, (e, v) => (e ? bad(e) : ok(v))));
  promisify.custom = Symbol.for('nodejs.util.promisify.custom');
  const util = {
    promisify, inspect, format,
    inherits(a, b) { Object.setPrototypeOf(a.prototype, b.prototype); Object.setPrototypeOf(a, b); },
    deprecate: (fn) => fn,
    types: { isPromise: tag('Promise'), isDate: tag('Date'), isRegExp: tag('RegExp'), isMap: tag('Map'), isSet: tag('Set'), isUint8Array: tag('Uint8Array'), isTypedArray: (v) => ArrayBuffer.isView(v) && !(v instanceof DataView), isArrayBuffer: tag('ArrayBuffer'), isAnyArrayBuffer: tag('ArrayBuffer'), isNativeError: (v) => v instanceof Error },
    get TextEncoder() { return G.TextEncoder; },
    get TextDecoder() { return G.TextDecoder; },
  };

  // assert
  const refuse = (message, or) => { if (message instanceof Error) throw message; const e = new Error(message || or); e.name = 'AssertionError'; e.code = 'ERR_ASSERTION'; throw e; };
  const assert = (v, m) => { if (!v) refuse(m, 'The expression evaluated to a falsy value'); };
  Object.assign(assert, {
    ok: assert,
    equal: (a, b, m) => { if (!(a == b)) refuse(m, `${inspect(a)} == ${inspect(b)}`); }, // eslint-disable-line eqeqeq
    notEqual: (a, b, m) => { if (a == b) refuse(m, `${inspect(a)} != ${inspect(b)}`); }, // eslint-disable-line eqeqeq
    strictEqual: (a, b, m) => { if (!Object.is(a, b)) refuse(m, `Expected values to be strictly equal: ${inspect(a)} !== ${inspect(b)}`); },
    notStrictEqual: (a, b, m) => { if (Object.is(a, b)) refuse(m, 'Expected values to be different'); },
    fail: (m) => refuse(m, 'Failed'),
  });

  const sleep = (ms, v) => new Promise((ok) => setTimeout(ok, ms, v));
  const querystring = {
    parse: (s) => { const out = Object.create(null); for (const [k, v] of new G.URLSearchParams(s)) out[k] = k in out ? [].concat(out[k], v) : v; return out; },
    stringify: (o) => Object.keys(o || {}).flatMap((k) => [].concat(o[k]).map((v) => encodeURIComponent(k) + '=' + encodeURIComponent(v === null || v === undefined ? '' : v))).join('&'),
    escape: encodeURIComponent,
    unescape: decodeURIComponent,
  };
  class StringDecoder {
    constructor(e) { this.encoding = e || 'utf8'; this._d = /^utf-?8$/i.test(this.encoding) ? new G.TextDecoder('utf-8', { ignoreBOM: true }) : null; }
    write(b) { return this._d ? this._d.decode(b, { stream: true }) : Buffer.from(b).toString(this.encoding); }
    end(b) { return (b ? this.write(b) : '') + (this._d ? this._d.decode() : ''); }
  }

  const make = {
    assert: () => assert,
    async_hooks: () => K.asyncHooks,
    buffer: () => ({ Buffer, Blob: G.Blob, File: G.File, atob: G.atob, btoa: G.btoa, constants: { MAX_LENGTH: 2 ** 32 } }),
    crypto: () => crypto,
    events: () => EventEmitter,
    module: () => ({ createRequire: () => require, builtinModules: Object.keys(make) }),
    path: () => shims.path,
    'path/posix': () => shims.path,
    perf_hooks: () => ({ performance: G.performance }),
    process: () => G.process,
    querystring: () => querystring,
    string_decoder: () => ({ StringDecoder }),
    timers: () => ({ setTimeout, setInterval, setImmediate, clearTimeout, clearInterval, clearImmediate }),
    'timers/promises': () => ({ setTimeout: sleep, setImmediate: (v) => sleep(0, v) }),
    url: () => ({ ...shims.url, URL: G.URL, URLSearchParams: G.URLSearchParams }),
    util: () => util,
    'util/types': () => util.types,
  };
  const made = new Map();
  function builtin(spec) {
    const name = String(spec).replace(/^node:/, '');
    if (!Object.hasOwn(make, name)) return undefined;
    if (!made.has(name)) made.set(name, make[name]());
    return made.get(name);
  }
  function require(spec) { return builtin(spec) || fail(`The module "${spec}"`); }
  // Bundled CommonJS packages ask for built-ins with it.
  Object.defineProperty(G, 'require', { value: require, writable: true, configurable: true, enumerable: false });
  Object.defineProperty(G, 'global', { value: G, writable: true, configurable: true, enumerable: false });
  K.builtin = builtin;
  K.EventEmitter = EventEmitter;

  const nothing = () => G.process;
  const out = (log) => ({ isTTY: false, columns: 80, write(s) { log(String(s).replace(/\n$/, '')); return true; } });
  const start = Date.now();
  G.process = {
    env: G.process.env,
    argv: [], execArgv: [], version: '', versions: {}, release: { name: 'krate' },
    pid: native.pid, platform: native.platform, arch: native.arch,
    cwd: () => native.cwd,
    getBuiltinModule: builtin,
    nextTick: (fn, ...args) => queueMicrotask(() => fn(...args)),
    uptime: () => (Date.now() - start) / 1000,
    hrtime: Object.assign((since) => { const n = performance.now(), s = Math.floor(n / 1000), ns = Math.round((n % 1000) * 1e6); return since ? [s - since[0], ns - since[1]] : [s, ns]; }, { bigint: () => BigInt(Math.round(performance.now() * 1e6)) }),
    emitWarning: (w) => console.warn(String((w && w.message) || w)),
    exit: () => fail('process.exit()'),
    stdout: out((s) => console.log(s)),
    stderr: out((s) => console.error(s)),
    on: nothing, once: nothing, off: nothing, addListener: nothing, removeListener: nothing, removeAllListeners: nothing,
    listenerCount: () => 0,
  };
})(globalThis, globalThis[Symbol.for('krate.web')]);
