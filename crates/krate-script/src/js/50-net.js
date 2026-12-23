// Text encoding, streams and fetch. Requests leave through the embedder's
// fetch; the answer comes back as events: head, chunks, end.

function utf8Encode(str) {
  str = String(str);
  let out = new Uint8Array(str.length * 3);
  let at = 0;
  for (let i = 0; i < str.length; i++) {
    let c = str.charCodeAt(i);
    if (c >= 0xd800 && c <= 0xdbff && i + 1 < str.length) {
      const d = str.charCodeAt(i + 1);
      if (d >= 0xdc00 && d <= 0xdfff) {
        c = 0x10000 + ((c - 0xd800) << 10) + (d - 0xdc00);
        i++;
      } else c = 0xfffd;
    } else if (c >= 0xd800 && c <= 0xdfff) c = 0xfffd;
    if (c < 0x80) out[at++] = c;
    else if (c < 0x800) {
      out[at++] = 0xc0 | (c >> 6);
      out[at++] = 0x80 | (c & 63);
    } else if (c < 0x10000) {
      out[at++] = 0xe0 | (c >> 12);
      out[at++] = 0x80 | ((c >> 6) & 63);
      out[at++] = 0x80 | (c & 63);
    } else {
      if (at + 4 > out.length) {
        const bigger = new Uint8Array(out.length + 64);
        bigger.set(out);
        out = bigger;
      }
      out[at++] = 0xf0 | (c >> 18);
      out[at++] = 0x80 | ((c >> 12) & 63);
      out[at++] = 0x80 | ((c >> 6) & 63);
      out[at++] = 0x80 | (c & 63);
    }
  }
  return out.slice(0, at);
}

class TextEncoder {
  get encoding() {
    return 'utf-8';
  }
  encode(input = '') {
    return utf8Encode(input);
  }
  encodeInto(source, dest) {
    const bytes = utf8Encode(source);
    const len = Math.min(bytes.length, dest.length);
    dest.set(bytes.subarray(0, len));
    return { read: source.length, written: len };
  }
}

function toBytes(input) {
  if (input === undefined || input === null) return new Uint8Array(0);
  if (input instanceof Uint8Array) return input;
  if (ArrayBuffer.isView(input)) return new Uint8Array(input.buffer, input.byteOffset, input.byteLength);
  if (input instanceof ArrayBuffer) return new Uint8Array(input);
  throw new TypeError('The provided value is not of type ArrayBuffer or ArrayBufferView.');
}

class TextDecoder {
  constructor(label = 'utf-8', options) {
    const l = String(label).toLowerCase();
    if (l !== 'utf-8' && l !== 'utf8' && l !== 'unicode-1-1-utf-8') throw new RangeError(`Failed to construct 'TextDecoder': The encoding label provided ('${label}') is invalid.`);
    this._fatal = !!(options && options.fatal);
    this._ignoreBOM = !!(options && options.ignoreBOM);
    this._rest = null;
    this._started = false;
  }
  get encoding() {
    return 'utf-8';
  }
  get fatal() {
    return this._fatal;
  }
  get ignoreBOM() {
    return this._ignoreBOM;
  }
  decode(input, options) {
    let bytes = toBytes(input);
    const stream = !!(options && options.stream);
    if (this._rest !== null) {
      const joined = new Uint8Array(this._rest.length + bytes.length);
      joined.set(this._rest);
      joined.set(bytes, this._rest.length);
      bytes = joined;
      this._rest = null;
    }
    let out = '';
    let i = 0;
    const len = bytes.length;
    const chunk = [];
    const bad = () => {
      if (this._fatal) throw new TypeError("Failed to execute 'decode' on 'TextDecoder': The encoded data was not valid.");
      chunk.push(0xfffd);
    };
    while (i < len) {
      const b = bytes[i];
      let need = 0;
      let c = 0;
      let min = 0;
      if (b < 0x80) {
        chunk.push(b);
        i++;
      } else {
        if (b >= 0xc2 && b <= 0xdf) {
          need = 1;
          c = b & 0x1f;
          min = 0x80;
        } else if (b >= 0xe0 && b <= 0xef) {
          need = 2;
          c = b & 0x0f;
          min = 0x800;
        } else if (b >= 0xf0 && b <= 0xf4) {
          need = 3;
          c = b & 0x07;
          min = 0x10000;
        } else {
          bad();
          i++;
          continue;
        }
        if (i + need >= len) {
          // The sequence runs past the input: keep it for the next chunk
          // of a stream when what is there is well formed.
          let valid = true;
          for (let k = 1; i + k < len; k++) if ((bytes[i + k] & 0xc0) !== 0x80) valid = false;
          if (stream && valid) {
            this._rest = bytes.slice(i);
            break;
          }
          bad();
          i++;
          continue;
        }
        let ok = true;
        for (let k = 1; k <= need; k++) {
          const x = bytes[i + k];
          if ((x & 0xc0) !== 0x80) {
            ok = false;
            break;
          }
          c = (c << 6) | (x & 0x3f);
        }
        if (!ok || c < min || c > 0x10ffff || (c >= 0xd800 && c <= 0xdfff)) {
          bad();
          i++;
          continue;
        }
        i += need + 1;
        if (c >= 0x10000) {
          c -= 0x10000;
          chunk.push(0xd800 + (c >> 10), 0xdc00 + (c & 0x3ff));
        } else chunk.push(c);
      }
      if (chunk.length >= 8192) {
        out += String.fromCharCode.apply(null, chunk);
        chunk.length = 0;
      }
    }
    if (chunk.length > 0) out += String.fromCharCode.apply(null, chunk);
    if (!this._started && out.length > 0) {
      this._started = true;
      if (!this._ignoreBOM && out.charCodeAt(0) === 0xfeff) out = out.slice(1);
    }
    if (!stream) this._started = false;
    return out;
  }
}

const B64 = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/';
function btoa(input) {
  const s = String(input);
  let out = '';
  for (let i = 0; i < s.length; i += 3) {
    const a = s.charCodeAt(i);
    const b = s.charCodeAt(i + 1);
    const c = s.charCodeAt(i + 2);
    if (a > 255 || b > 255 || c > 255) throw domError('InvalidCharacterError', "Failed to execute 'btoa' on 'Window': The string to be encoded contains characters outside of the Latin1 range.");
    const t = (a << 16) | ((b || 0) << 8) | (c || 0);
    out += B64[t >> 18] + B64[(t >> 12) & 63] + (i + 1 < s.length ? B64[(t >> 6) & 63] : '=') + (i + 2 < s.length ? B64[t & 63] : '=');
  }
  return out;
}
function atob(input) {
  const s = String(input).replace(/[\t\n\f\r ]/g, '').replace(/=+$/, '');
  if (s.length % 4 === 1 || /[^A-Za-z0-9+/]/.test(s)) throw domError('InvalidCharacterError', "Failed to execute 'atob' on 'Window': The string to be decoded is not correctly encoded.");
  let out = '';
  let acc = 0;
  let bits = 0;
  for (let i = 0; i < s.length; i++) {
    acc = (acc << 6) | B64.indexOf(s[i]);
    bits += 6;
    if (bits >= 8) {
      bits -= 8;
      out += String.fromCharCode((acc >> bits) & 255);
    }
  }
  return out;
}

class Headers {
  constructor(init) {
    this._list = [];
    if (init === undefined || init === null) return;
    if (init instanceof Headers) this._list = init._list.map((p) => [p[0], p[1]]);
    else if (typeof init[Symbol.iterator] === 'function') for (const [k, v] of init) this.append(k, v);
    else for (const k of Object.keys(init)) this.append(k, init[k]);
  }
  append(k, v) {
    k = String(k).toLowerCase();
    if (!/^[!#$%&'*+\-.^_`|~0-9a-z]+$/.test(k)) throw new TypeError(`Failed to execute 'append' on 'Headers': Invalid name`);
    this._list.push([k, String(v).trim()]);
  }
  delete(k) {
    k = String(k).toLowerCase();
    this._list = this._list.filter((p) => p[0] !== k);
  }
  get(k) {
    k = String(k).toLowerCase();
    const all = this._list.filter((p) => p[0] === k).map((p) => p[1]);
    return all.length === 0 ? null : all.join(', ');
  }
  getSetCookie() {
    return this._list.filter((p) => p[0] === 'set-cookie').map((p) => p[1]);
  }
  has(k) {
    k = String(k).toLowerCase();
    return this._list.some((p) => p[0] === k);
  }
  set(k, v) {
    this.delete(k);
    this.append(k, v);
  }
  _sorted() {
    const names = [...new Set(this._list.map((p) => p[0]))].sort();
    return names.map((k) => [k, this.get(k)]);
  }
  forEach(fn, thisArg) {
    for (const [k, v] of this._sorted()) fn.call(thisArg, v, k, this);
  }
  keys() {
    return this._sorted()
      .map((p) => p[0])
      .values();
  }
  values() {
    return this._sorted()
      .map((p) => p[1])
      .values();
  }
  entries() {
    return this._sorted().values();
  }
  [Symbol.iterator]() {
    return this.entries();
  }
  _flat() {
    const out = [];
    for (const [k, v] of this._list) out.push(k, v);
    return out;
  }
}

class Blob {
  constructor(parts = [], options) {
    const chunks = [];
    let size = 0;
    for (const p of parts) {
      let b;
      if (p instanceof Blob) b = p._bytes;
      else if (p instanceof ArrayBuffer || ArrayBuffer.isView(p)) b = toBytes(p).slice();
      else b = utf8Encode(String(p));
      chunks.push(b);
      size += b.length;
    }
    const bytes = new Uint8Array(size);
    let at = 0;
    for (const c of chunks) {
      bytes.set(c, at);
      at += c.length;
    }
    this._bytes = bytes;
    this._type = options && options.type !== undefined ? String(options.type).toLowerCase() : '';
  }
  get size() {
    return this._bytes.length;
  }
  get type() {
    return this._type;
  }
  text() {
    return Promise.resolve(new TextDecoder().decode(this._bytes));
  }
  arrayBuffer() {
    return Promise.resolve(this._bytes.slice().buffer);
  }
  bytes() {
    return Promise.resolve(this._bytes.slice());
  }
  slice(start = 0, end = this._bytes.length, type = '') {
    const b = new Blob([], { type });
    b._bytes = this._bytes.slice(start, end);
    return b;
  }
  stream() {
    const bytes = this._bytes;
    return new ReadableStream({
      start(c) {
        if (bytes.length > 0) c.enqueue(bytes.slice());
        c.close();
      },
    });
  }
}
class File extends Blob {
  constructor(parts, name, options) {
    super(parts, options);
    this.name = String(name);
    this.lastModified = options && options.lastModified !== undefined ? Number(options.lastModified) : Date.now();
  }
}

class FormData {
  constructor(form, submitter) {
    this._list = [];
    if (form !== undefined && form !== null) {
      if (form[kLocal] !== 'form') throw new TypeError("Failed to construct 'FormData': parameter 1 is not of type 'HTMLFormElement'.");
      for (const [k, v] of formEntries(form, submitter || null)) this._list.push([k, v]);
    }
  }
  static _value(v, filename) {
    if (v instanceof Blob) return v instanceof File && filename === undefined ? v : new File([v], filename === undefined ? 'blob' : filename, { type: v.type });
    return String(v);
  }
  append(k, v, filename) {
    this._list.push([String(k), FormData._value(v, filename)]);
  }
  delete(k) {
    k = String(k);
    this._list = this._list.filter((p) => p[0] !== k);
  }
  get(k) {
    k = String(k);
    const p = this._list.find((x) => x[0] === k);
    return p ? p[1] : null;
  }
  getAll(k) {
    k = String(k);
    return this._list.filter((x) => x[0] === k).map((x) => x[1]);
  }
  has(k) {
    k = String(k);
    return this._list.some((x) => x[0] === k);
  }
  set(k, v, filename) {
    k = String(k);
    const value = FormData._value(v, filename);
    const i = this._list.findIndex((x) => x[0] === k);
    if (i < 0) this._list.push([k, value]);
    else {
      this._list[i][1] = value;
      this._list = this._list.filter((x, j) => j <= i || x[0] !== k);
    }
  }
  forEach(fn, thisArg) {
    for (const [k, v] of this._list) fn.call(thisArg, v, k, this);
  }
  keys() {
    return this._list.map((p) => p[0]).values();
  }
  values() {
    return this._list.map((p) => p[1]).values();
  }
  entries() {
    return this._list.map((p) => [p[0], p[1]]).values();
  }
  [Symbol.iterator]() {
    return this.entries();
  }
}

function multipart(form) {
  const boundary = `----KrateFormBoundary${crypto.randomUUID().replace(/-/g, '').slice(0, 16)}`;
  const parts = [];
  const esc = (s) => s.replace(/\r?\n/g, '%0D%0A').replace(/"/g, '%22');
  for (const [k, v] of form._list) {
    if (typeof v === 'string') parts.push(`--${boundary}\r\nContent-Disposition: form-data; name="${esc(k)}"\r\n\r\n${v}\r\n`);
    else {
      parts.push(`--${boundary}\r\nContent-Disposition: form-data; name="${esc(k)}"; filename="${esc(v.name)}"\r\nContent-Type: ${v.type || 'application/octet-stream'}\r\n\r\n`);
      parts.push(v);
      parts.push('\r\n');
    }
  }
  parts.push(`--${boundary}--\r\n`);
  return { bytes: new Blob(parts)._bytes, type: `multipart/form-data; boundary=${boundary}` };
}

// A readable stream of chunks: enough for response bodies and readers.

class ReadableStreamDefaultController {
  constructor(stream) {
    this._stream = stream;
  }
  get desiredSize() {
    return this._stream._state === 'readable' ? Math.max(0, 1 - this._stream._queue.length) : 0;
  }
  enqueue(chunk) {
    const s = this._stream;
    if (s._state !== 'readable' || s._closing) throw new TypeError('The stream is not in a state that permits enqueue');
    if (s._waiting.length > 0) s._waiting.shift().resolve({ value: chunk, done: false });
    else s._queue.push(chunk);
  }
  close() {
    const s = this._stream;
    if (s._state !== 'readable') return;
    s._closing = true;
    if (s._queue.length === 0) s._finish();
  }
  error(e) {
    const s = this._stream;
    if (s._state !== 'readable') return;
    s._state = 'errored';
    s._error = e;
    s._queue.length = 0;
    for (const w of s._waiting.splice(0)) w.reject(e);
    if (s._closed) s._closed.reject(e);
  }
}

class ReadableStream {
  constructor(source = {}) {
    this._state = 'readable';
    this._queue = [];
    this._waiting = [];
    this._closing = false;
    this._locked = false;
    this._source = source;
    this._closed = null;
    this._pulling = false;
    this._controller = new ReadableStreamDefaultController(this);
    if (typeof source.start === 'function') {
      try {
        source.start(this._controller);
      } catch (e) {
        this._controller.error(e);
      }
    }
  }
  get locked() {
    return this._locked;
  }
  _finish() {
    this._state = 'closed';
    for (const w of this._waiting.splice(0)) w.resolve({ value: undefined, done: true });
    if (this._closed) this._closed.resolve();
  }
  _read() {
    if (this._queue.length > 0) {
      const value = this._queue.shift();
      if (this._closing && this._queue.length === 0) this._finish();
      return Promise.resolve({ value, done: false });
    }
    if (this._state === 'closed') return Promise.resolve({ value: undefined, done: true });
    if (this._state === 'errored') return Promise.reject(this._error);
    const p = new Promise((resolve, reject) => this._waiting.push({ resolve, reject }));
    if (typeof this._source.pull === 'function' && !this._pulling) {
      this._pulling = true;
      Promise.resolve()
        .then(() => this._source.pull(this._controller))
        .then(
          () => {
            this._pulling = false;
          },
          (e) => {
            this._pulling = false;
            this._controller.error(e);
          }
        );
    }
    return p;
  }
  _cancel(reason) {
    if (this._state !== 'readable') return Promise.resolve();
    this._queue.length = 0;
    this._finish();
    try {
      if (typeof this._source.cancel === 'function') return Promise.resolve(this._source.cancel(reason)).then(() => undefined);
    } catch (e) {
      return Promise.reject(e);
    }
    return Promise.resolve();
  }
  getReader() {
    if (this._locked) throw new TypeError("Failed to execute 'getReader' on 'ReadableStream': ReadableStreamDefaultReader constructor can only accept readable streams that are not yet locked to a reader");
    this._locked = true;
    const stream = this;
    let released = false;
    let resolve;
    let reject;
    const closed = new Promise((a, b) => {
      resolve = a;
      reject = b;
    });
    closed.catch(() => {});
    stream._closed = { resolve, reject };
    if (stream._state === 'closed') resolve();
    else if (stream._state === 'errored') reject(stream._error);
    return {
      closed,
      read() {
        if (released) return Promise.reject(new TypeError('This readable stream reader has been released and cannot be used to read from its previous owner stream'));
        return stream._read();
      },
      cancel(reason) {
        return stream._cancel(reason);
      },
      releaseLock() {
        released = true;
        stream._locked = false;
        stream._closed = null;
      },
    };
  }
  cancel(reason) {
    if (this._locked) return Promise.reject(new TypeError('Cannot cancel a locked stream'));
    return this._cancel(reason);
  }
  tee() {
    const reader = this.getReader();
    const controllers = [];
    const make = () =>
      new ReadableStream({
        start(c) {
          controllers.push(c);
        },
      });
    const a = make();
    const b = make();
    const step = () =>
      reader.read().then(
        ({ value, done }) => {
          if (done) {
            for (const c of controllers) c.close();
            return;
          }
          for (const c of controllers) c.enqueue(value);
          return step();
        },
        (e) => {
          for (const c of controllers) c.error(e);
        }
      );
    step();
    return [a, b];
  }
  pipeThrough(transform) {
    const reader = this.getReader();
    const writer = transform.writable.getWriter();
    const step = () =>
      reader.read().then(({ value, done }) => {
        if (done) return writer.close();
        return Promise.resolve(writer.write(value)).then(step);
      });
    step().catch((e) => writer.abort(e));
    return transform.readable;
  }
  pipeTo(writable) {
    const reader = this.getReader();
    const writer = writable.getWriter();
    const step = () =>
      reader.read().then(({ value, done }) => {
        if (done) return writer.close();
        return Promise.resolve(writer.write(value)).then(step);
      });
    return step();
  }
  values() {
    const reader = this.getReader();
    return {
      next: () => reader.read(),
      return: () => {
        reader.releaseLock();
        return Promise.resolve({ value: undefined, done: true });
      },
      [Symbol.asyncIterator]() {
        return this;
      },
    };
  }
  [Symbol.asyncIterator]() {
    return this.values();
  }
}

class WritableStream {
  constructor(sink = {}) {
    this._sink = sink;
    this._locked = false;
    this._chain = Promise.resolve(typeof sink.start === 'function' ? sink.start({ error() {} }) : undefined);
  }
  get locked() {
    return this._locked;
  }
  getWriter() {
    this._locked = true;
    const stream = this;
    return {
      ready: Promise.resolve(),
      closed: new Promise(() => {}),
      desiredSize: 1,
      write(chunk) {
        stream._chain = stream._chain.then(() => (typeof stream._sink.write === 'function' ? stream._sink.write(chunk) : undefined));
        return stream._chain;
      },
      close() {
        stream._chain = stream._chain.then(() => (typeof stream._sink.close === 'function' ? stream._sink.close() : undefined));
        return stream._chain;
      },
      abort(reason) {
        return Promise.resolve(typeof stream._sink.abort === 'function' ? stream._sink.abort(reason) : undefined);
      },
      releaseLock() {
        stream._locked = false;
      },
    };
  }
}

class TransformStream {
  constructor(transformer = {}) {
    let controller;
    this.readable = new ReadableStream({
      start(c) {
        controller = c;
      },
    });
    const api = {
      enqueue: (chunk) => controller.enqueue(chunk),
      error: (e) => controller.error(e),
      terminate: () => controller.close(),
    };
    this.writable = new WritableStream({
      start: () => (typeof transformer.start === 'function' ? transformer.start(api) : undefined),
      write: (chunk) => (typeof transformer.transform === 'function' ? transformer.transform(chunk, api) : api.enqueue(chunk)),
      close: () => Promise.resolve(typeof transformer.flush === 'function' ? transformer.flush(api) : undefined).then(() => controller.close()),
      abort: (e) => controller.error(e),
    });
  }
}

class TextDecoderStream extends TransformStream {
  constructor(label, options) {
    const decoder = new TextDecoder(label, options);
    super({
      transform(chunk, c) {
        const text = decoder.decode(chunk, { stream: true });
        if (text !== '') c.enqueue(text);
      },
      flush(c) {
        const text = decoder.decode();
        if (text !== '') c.enqueue(text);
      },
    });
  }
}
class TextEncoderStream extends TransformStream {
  constructor() {
    super({
      transform(chunk, c) {
        c.enqueue(utf8Encode(chunk));
      },
    });
  }
}

// A body as bytes, with the content type it implies.
function extractBody(body) {
  if (body === undefined || body === null) return { bytes: null, type: null, stream: null };
  if (typeof body === 'string') return { bytes: utf8Encode(body), type: 'text/plain;charset=UTF-8', stream: null };
  if (body instanceof URLSearchParams) return { bytes: utf8Encode(body.toString()), type: 'application/x-www-form-urlencoded;charset=UTF-8', stream: null };
  if (body instanceof FormData) {
    const m = multipart(body);
    return { bytes: m.bytes, type: m.type, stream: null };
  }
  if (body instanceof Blob) return { bytes: body._bytes, type: body.type || null, stream: null };
  if (body instanceof ArrayBuffer || ArrayBuffer.isView(body)) return { bytes: toBytes(body).slice(), type: null, stream: null };
  if (body instanceof ReadableStream) return { bytes: null, type: null, stream: body };
  return { bytes: utf8Encode(String(body)), type: 'text/plain;charset=UTF-8', stream: null };
}

function bytesStream(bytes) {
  return new ReadableStream({
    start(c) {
      if (bytes !== null && bytes.length > 0) c.enqueue(bytes);
      c.close();
    },
  });
}

function drain(stream) {
  const reader = stream.getReader();
  const chunks = [];
  let size = 0;
  const step = () =>
    reader.read().then(({ value, done }) => {
      if (done) {
        const out = new Uint8Array(size);
        let at = 0;
        for (const c of chunks) {
          out.set(c, at);
          at += c.length;
        }
        return out;
      }
      const b = typeof value === 'string' ? utf8Encode(value) : toBytes(value);
      chunks.push(b);
      size += b.length;
      return step();
    });
  return step();
}

// The body members Request and Response share.
const Body = {
  get bodyUsed() {
    return this._used === true;
  },
  get body() {
    if (this._bytes === null && this._stream === null) return null;
    if (this._stream === null) this._stream = bytesStream(this._bytes);
    return this._stream;
  },
  _consume() {
    if (this._used) return Promise.reject(new TypeError(`Failed to execute 'text' on '${this.constructor.name}': body stream already read`));
    this._used = true;
    if (this._stream !== null) {
      if (this._stream.locked) return Promise.reject(new TypeError('body stream is locked'));
      return drain(this._stream);
    }
    return Promise.resolve(this._bytes === null ? new Uint8Array(0) : this._bytes);
  },
  text() {
    return this._consume().then((b) => new TextDecoder().decode(b));
  },
  json() {
    return this._consume().then((b) => {
      try {
        return JSON.parse(new TextDecoder().decode(b));
      } catch (e) {
        throw new SyntaxError(`Failed to execute 'json' on '${this.constructor.name}': ${e.message}`);
      }
    });
  },
  arrayBuffer() {
    return this._consume().then((b) => b.slice().buffer);
  },
  bytes() {
    return this._consume().then((b) => b.slice());
  },
  blob() {
    const type = this.headers.get('content-type') || '';
    return this._consume().then((b) => new Blob([b], { type }));
  },
  formData() {
    const type = this.headers.get('content-type') || '';
    return this._consume().then((b) => {
      const form = new FormData();
      if (type.includes('application/x-www-form-urlencoded')) {
        for (const [k, v] of new URLSearchParams(new TextDecoder().decode(b))) form.append(k, v);
        return form;
      }
      throw new TypeError('Failed to fetch');
    });
  },
};

class Request {
  constructor(input, init = {}) {
    const from = input instanceof Request ? input : null;
    this.url = from ? from.url : new URL(String(input), documentTarget.baseURI).href;
    this.method = String(init.method || (from ? from.method : 'GET')).toUpperCase();
    this.headers = new Headers(init.headers || (from ? from.headers : undefined));
    this.signal = init.signal || (from ? from.signal : new AbortController().signal);
    this.credentials = init.credentials || (from ? from.credentials : 'same-origin');
    this.mode = init.mode || (from ? from.mode : 'cors');
    this.cache = init.cache || (from ? from.cache : 'default');
    this.redirect = init.redirect || (from ? from.redirect : 'follow');
    this.referrer = 'about:client';
    this.referrerPolicy = init.referrerPolicy || '';
    this.integrity = init.integrity || '';
    this.keepalive = !!init.keepalive;
    this.duplex = init.duplex || 'half';
    this.destination = '';
    let body = init.body;
    if ((body === undefined || body === null) && from) {
      this._bytes = from._bytes;
      this._stream = from._stream;
    } else {
      if (body !== undefined && body !== null && (this.method === 'GET' || this.method === 'HEAD')) throw new TypeError("Failed to construct 'Request': Request with GET/HEAD method cannot have body.");
      const b = extractBody(body);
      this._bytes = b.bytes;
      this._stream = b.stream;
      if (b.type !== null && !this.headers.has('content-type')) this.headers.set('content-type', b.type);
    }
    this._used = false;
  }
  clone() {
    return new Request(this);
  }
}
mixin(Request.prototype, Body);

class Response {
  constructor(body, init = {}) {
    const status = init.status === undefined ? 200 : Number(init.status);
    if (status < 200 || status > 599) throw new RangeError(`Failed to construct 'Response': The status provided (${status}) is outside the range [200, 599].`);
    this.status = status;
    this.statusText = init.statusText === undefined ? '' : String(init.statusText);
    this.headers = new Headers(init.headers);
    this.type = 'default';
    this.url = '';
    this.redirected = false;
    const b = extractBody(body);
    this._bytes = b.bytes;
    this._stream = b.stream;
    if (b.type !== null && !this.headers.has('content-type')) this.headers.set('content-type', b.type);
    this._used = false;
  }
  get ok() {
    return this.status >= 200 && this.status <= 299;
  }
  clone() {
    if (this._used) throw new TypeError("Failed to execute 'clone' on 'Response': Response body is already used");
    const r = new Response(null, { status: this.status, statusText: this.statusText, headers: this.headers });
    r.url = this.url;
    r.type = this.type;
    r.redirected = this.redirected;
    if (this._stream !== null) {
      const [a, b] = this._stream.tee();
      this._stream = a;
      r._stream = b;
    } else r._bytes = this._bytes;
    return r;
  }
  static error() {
    const r = new Response(null, { status: 200 });
    r.status = 0;
    r.type = 'error';
    return r;
  }
  static redirect(url, status = 302) {
    return new Response(null, { status, headers: { location: new URL(String(url), documentTarget.baseURI).href } });
  }
  static json(data, init = {}) {
    const headers = new Headers(init.headers);
    if (!headers.has('content-type')) headers.set('content-type', 'application/json');
    return new Response(JSON.stringify(data), { ...init, headers });
  }
}
mixin(Response.prototype, Body);

const fetches = new Map();
let fetchSeq = 0;

function fetch(input, init) {
  return new Promise((resolve, reject) => {
    let request;
    try {
      request = new Request(input, init);
    } catch (e) {
      reject(e);
      return;
    }
    const signal = request.signal;
    if (signal.aborted) {
      reject(signal.reason);
      return;
    }
    const start = (bytes) => {
      const id = ++fetchSeq;
      const entry = { resolve, reject, controller: null, response: null, request };
      fetches.set(id, entry);
      const onAbort = () => {
        if (!fetches.has(id)) return;
        fetches.delete(id);
        n.fetchAbort(id);
        if (entry.response === null) reject(signal.reason);
        else if (entry.controller !== null) entry.controller.error(signal.reason);
      };
      signal.addEventListener('abort', onAbort, { once: true });
      entry.unlisten = () => signal.removeEventListener('abort', onAbort);
      n.fetch(id, request.method, request.url, request.headers._flat(), bytes === null ? undefined : bytes);
    };
    if (request._stream !== null) {
      request._used = true;
      drain(request._stream).then(start, reject);
    } else start(request._bytes);
  });
}

// The embedder's answer: 0 head, 1 chunk, 2 end, 3 error.
function fetchEvent(id, kind, a, b, c) {
  const entry = fetches.get(id);
  if (entry === undefined) return;
  switch (kind) {
    case 0: {
      const nobody = a === 204 || a === 205 || a === 304 || entry.request.method === 'HEAD';
      const stream = new ReadableStream({
        start(controller) {
          entry.controller = controller;
        },
        cancel() {
          if (fetches.delete(id)) n.fetchAbort(id);
        },
      });
      const headers = new Headers();
      for (let i = 0; i < c.length; i += 2) headers.append(c[i], c[i + 1]);
      const response = new Response(null, { status: a >= 200 && a <= 599 ? a : 200, statusText: b, headers });
      response.status = a;
      response.url = entry.request.url;
      response.type = 'basic';
      if (!nobody) response._stream = stream;
      entry.response = response;
      // What a browser's console says about a failed load.
      if (a >= 400) n.log(3, `Failed to load resource: the server responded with a status of ${a} (${b})`, '');
      entry.resolve(response);
      break;
    }
    case 1:
      if (entry.controller !== null) {
        try {
          entry.controller.enqueue(a);
        } catch {}
      }
      break;
    case 2:
      fetches.delete(id);
      if (entry.unlisten) entry.unlisten();
      if (entry.controller !== null) entry.controller.close();
      break;
    default:
      fetches.delete(id);
      if (entry.unlisten) entry.unlisten();
      if (entry.response === null) entry.reject(new TypeError('Failed to fetch'));
      else if (entry.controller !== null) entry.controller.error(new TypeError(String(a || 'network error')));
  }
}

// XMLHttpRequest over the same path, asynchronous only.
class XMLHttpRequestEventTarget extends EventTarget {}
defineHandlers(XMLHttpRequestEventTarget.prototype, ['abort', 'error', 'load', 'loadend', 'loadstart', 'progress', 'timeout', 'readystatechange']);
class XMLHttpRequest extends XMLHttpRequestEventTarget {
  constructor() {
    super();
    this.readyState = 0;
    this.status = 0;
    this.statusText = '';
    this.responseText = '';
    this.response = '';
    this.responseType = '';
    this.responseURL = '';
    this.timeout = 0;
    this.withCredentials = false;
    this.upload = new XMLHttpRequestEventTarget();
    this._headers = new Headers();
    this._response = null;
    this._abort = null;
  }
  _state(s) {
    this.readyState = s;
    dispatch(this, new Event('readystatechange'), false);
  }
  open(method, url, async = true) {
    if (!async) throw domError('NotSupportedError', 'Synchronous XMLHttpRequest is not supported.');
    this._method = String(method);
    this._url = new URL(String(url), documentTarget.baseURI).href;
    this._headers = new Headers();
    this._state(1);
  }
  setRequestHeader(k, v) {
    this._headers.append(k, v);
  }
  getResponseHeader(k) {
    return this._response === null ? null : this._response.headers.get(k);
  }
  getAllResponseHeaders() {
    if (this._response === null) return '';
    return [...this._response.headers].map(([k, v]) => `${k}: ${v}\r\n`).join('');
  }
  overrideMimeType() {}
  send(body) {
    this._abort = new AbortController();
    dispatch(this, new ProgressEvent('loadstart'), false);
    fetch(this._url, { method: this._method, headers: this._headers, body: body === undefined ? null : body, signal: this._abort.signal })
      .then((res) => {
        this._response = res;
        this.status = res.status;
        this.statusText = res.statusText;
        this.responseURL = res.url;
        this._state(2);
        return res.arrayBuffer();
      })
      .then((buf) => {
        this._state(3);
        const text = new TextDecoder().decode(buf);
        if (this.responseType === '' || this.responseType === 'text') {
          this.responseText = text;
          this.response = text;
        } else if (this.responseType === 'json') {
          try {
            this.response = JSON.parse(text);
          } catch {
            this.response = null;
          }
        } else if (this.responseType === 'arraybuffer') this.response = buf;
        else if (this.responseType === 'blob') this.response = new Blob([buf]);
        this._state(4);
        dispatch(this, new ProgressEvent('load', { loaded: buf.byteLength, total: buf.byteLength }), false);
        dispatch(this, new ProgressEvent('loadend'), false);
      })
      .catch((e) => {
        this._state(4);
        dispatch(this, new ProgressEvent(e && e.name === 'AbortError' ? 'abort' : 'error'), false);
        dispatch(this, new ProgressEvent('loadend'), false);
      });
  }
  abort() {
    if (this._abort !== null) this._abort.abort();
  }
}
for (const [k, v] of [['UNSENT', 0], ['OPENED', 1], ['HEADERS_RECEIVED', 2], ['LOADING', 3], ['DONE', 4]]) {
  XMLHttpRequest[k] = v;
  XMLHttpRequest.prototype[k] = v;
}
