// Text encoding, streams and fetch. Requests leave through the embedder's
// fetch; the answer comes back as events: head, chunks, end.

function utf8Encode(str) {
  return n.utf8Encode(String(str).toWellFormed());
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
    const read = n.utf8Decode(bytes, stream);
    if (!read[2] && this._fatal) throw new TypeError("Failed to execute 'decode' on 'TextDecoder': The encoded data was not valid.");
    if (read[1] < bytes.length) this._rest = bytes.slice(read[1]);
    let out = read[0];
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

// A file of the user, whose bytes are read when a script asks for them.
class UserFile extends File {
  constructor(handle, facts) {
    super([], facts[0], { type: facts[1], lastModified: facts[3] || Date.now() });
    this._handle = handle;
    this._size = facts[2];
    this._read = null;
    transferRegistry.register(this, handle);
  }
  get _bytes() {
    if (this._handle === undefined) return this._none || new Uint8Array(0);
    if (this._read === null) this._read = n.dtFileBytes(this._handle) || new Uint8Array(0);
    return this._read;
  }
  set _bytes(v) {
    this._none = v;
  }
  get size() {
    return this._size;
  }
}
Object.defineProperty(UserFile, 'name', { value: 'File' });

class FileList {
  item(i) {
    return this[i] || null;
  }
  [Symbol.iterator]() {
    return Array.prototype[Symbol.iterator].call(this);
  }
}
function fileList(files) {
  const list = Object.create(FileList.prototype);
  files.forEach((f, i) => (list[i] = f));
  Object.defineProperty(list, 'length', { value: files.length });
  return list;
}

const transferRegistry = new FinalizationRegistry((handle) => n.dtFree(handle));
const transferObjects = new Map();
// The files scripts put into transfers, which come out as the same objects.
const givenFiles = [];

function transferOf(handle) {
  const known = transferObjects.get(handle);
  const old = known === undefined ? undefined : known.deref();
  if (old !== undefined) return old;
  const d = Object.create(DataTransfer.prototype);
  d._open(handle);
  return d;
}

// The files the user chose for an input, or dropped on it, into its state.
n.givenFiles = (id, state) => {
  const given = n.inputFiles(id);
  if (given.length === 0 || given[1] === state.filesTimes) return;
  state.filesTimes = given[1];
  state.files = transferOf(given[0]).files;
};

class DataTransferItem {
  constructor(transfer, kind, type, at) {
    this._t = transfer;
    this.kind = kind;
    this.type = type;
    this._at = at;
  }
  getAsString(callback) {
    if (this.kind !== 'string' || typeof callback !== 'function') return;
    const text = n.dtGet(this._t._handle, this.type);
    queueTask(() => callback(text));
  }
  getAsFile() {
    return this.kind === 'file' ? this._t._file(this._at) : null;
  }
  webkitGetAsEntry() {
    return null;
  }
}

class DataTransferItemList {
  constructor(transfer) {
    this._t = transfer;
  }
  _all() {
    const flat = n.dtItems(this._t._handle);
    const out = [];
    for (let i = 0; i < flat.length; i += 2) out.push(new DataTransferItem(this._t, flat[i], flat[i + 1], i / 2));
    return out;
  }
  get length() {
    return n.dtItems(this._t._handle).length / 2;
  }
  add(data, type) {
    if (data instanceof File) {
      givenFiles.push(data);
      n.dtAddFile(this._t._handle, data.name, data.type, data._bytes, givenFiles.length);
    } else {
      type = String(type).toLowerCase();
      if (n.dtItems(this._t._handle).some((v, i, all) => i % 2 === 1 && v === type && all[i - 1] === 'string')) throw domError('NotSupportedError', `Failed to execute 'add' on 'DataTransferItemList': An item already exists for type '${type}'.`);
      n.dtSet(this._t._handle, type, String(data));
    }
    return this._all().pop() || null;
  }
  remove(i) {
    n.dtRemove(this._t._handle, i);
  }
  clear() {
    for (let i = this.length; i > 0; i--) n.dtRemove(this._t._handle, i - 1);
  }
  [Symbol.iterator]() {
    return this._all().values();
  }
}

class DataTransfer {
  constructor() {
    this._open(n.dtNew());
  }
  _open(handle) {
    Object.defineProperty(this, '_handle', { value: handle });
    transferObjects.set(handle, new WeakRef(this));
    transferRegistry.register(this, handle);
  }
  get dropEffect() {
    return n.dtEffects(this._handle)[0] || 'none';
  }
  set dropEffect(v) {
    if (this._dragged) n.dtSetEffect(this._handle, 0, String(v));
  }
  get effectAllowed() {
    const v = n.dtEffects(this._handle)[1] || 'none';
    // One that a script made is not that of a drag.
    return v === 'uninitialized' && !this._dragged ? 'none' : v;
  }
  set effectAllowed(v) {
    if (this._dragged) n.dtSetEffect(this._handle, 1, String(v));
  }
  get items() {
    if (this._items === undefined) {
      const list = new DataTransferItemList(this);
      Object.defineProperty(this, '_items', {
        value: new Proxy(list, {
          get(target, p) {
            const i = indexProp(p);
            return i >= 0 ? target._all()[i] : Reflect.get(target, p, target);
          },
        }),
      });
    }
    return this._items;
  }
  get types() {
    return Object.freeze(n.dtTypes(this._handle));
  }
  _file(at) {
    const facts = n.dtFile(this._handle, at);
    if (facts.length === 0) return null;
    const given = facts[4] > 0 && facts[4] <= givenFiles.length ? givenFiles[facts[4] - 1] : undefined;
    return given !== undefined ? given : new UserFile(n.dtFileKeep(this._handle, at), facts);
  }
  get files() {
    const flat = n.dtItems(this._handle);
    const out = [];
    for (let i = 0; i < flat.length; i += 2) {
      const f = flat[i] === 'file' ? this._file(i / 2) : null;
      if (f !== null) out.push(f);
    }
    return fileList(out);
  }
  getData(format) {
    return n.dtGet(this._handle, String(format));
  }
  setData(format, data) {
    n.dtSet(this._handle, String(format), String(data));
  }
  clearData(format) {
    if (format === undefined) n.dtClear(this._handle);
    else n.dtClear(this._handle, String(format));
  }
  setDragImage(el, x, y) {
    if (el !== null && el !== undefined && el[kId] !== undefined) n.dtImage(this._handle, el[kId], Number(x) || 0, Number(y) || 0);
  }
}

class ClipboardItem {
  constructor(items, options) {
    const types = Object.keys(items || {});
    if (types.length === 0) throw new TypeError("Failed to construct 'ClipboardItem': Empty dictionary argument");
    this._items = items;
    this.types = Object.freeze(types);
    this.presentationStyle = (options && options.presentationStyle) || 'unspecified';
  }
  async getType(type) {
    if (!Object.prototype.hasOwnProperty.call(this._items, type)) throw domError('NotFoundError', "Failed to execute 'getType' on 'ClipboardItem': The type was not found");
    const v = await this._items[type];
    return v instanceof Blob ? v : new Blob([v], { type });
  }
  static supports(type) {
    return type === 'text/plain' || type === 'text/html' || type === 'image/png' || type === 'image/svg+xml' || type.startsWith('web ');
  }
}

class FormData {
  constructor(form, submitter) {
    this._list = [];
    if (form !== undefined && form !== null) {
      if (form[kLocal] !== 'form') throw new TypeError("Failed to construct 'FormData': parameter 1 is not of type 'HTMLFormElement'.");
      for (const [k, v] of formEntries(form, submitter || null)) this._list.push([k, v]);
      // Fields that are not controls add theirs now.
      const event = new Event('formdata', { bubbles: true });
      event.formData = this;
      event._trusted = true;
      dispatch(form, event, true);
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
