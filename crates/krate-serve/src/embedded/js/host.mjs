// The host of core.mjs in an engine of the server's own process. The Rust side
// (engine.rs) calls `request` and `event`; `native` has what it offers.

import { createCore, headerText } from 'krate:core';

const K = globalThis[Symbol.for('krate.web')];
const { server: native, EventEmitter: Emitter } = K;
// Code of the site must not answer requests, or read what seals them.
delete K.server;
const { bodyState, bodyBytes } = K.need('fetch');
const { ReadableStream } = globalThis;

// The original: code of the site may replace the global one.
const ask = globalThis.fetch;
const HOT = native.hot;

const modules = new Map();
function load(file) {
  if (HOT) return import(file + '?v=' + native.version(file));
  let m = modules.get(file);
  if (!m) {
    m = import(file);
    m.catch(() => modules.delete(file));
    modules.set(file, m);
  }
  return m;
}

const manifests = new Map();
function manifest(dir) {
  const hit = manifests.get(dir);
  const text = native.manifest(dir, hit ? hit.version : '');
  if (text === null) return null;
  if (text === '' && hit) return hit.value;
  const cut = text.indexOf('\n');
  let value = { actions: [] };
  try { value = JSON.parse(text.slice(cut + 1)); } catch {}
  manifests.set(dir, { version: text.slice(0, cut), value });
  return value;
}

// What seals bound arguments (runtime/action-seal.ts) reads the key from the
// manifest of the actions, and nothing else is there to read.
const files = {
  readFileSync(file) {
    const at = String(file).replace(/[\\/]manifest\.json$/, '');
    const text = at === String(file) ? null : native.manifest(at, '');
    if (text === null) throw new Error('KR7160: no file can be read on the embedded engine: ' + file);
    return text.slice(text.indexOf('\n') + 1);
  },
};
const { getBuiltinModule } = process;
process.getBuiltinModule = (name) => (name === 'node:fs' ? files : getBuiltinModule(name));

const core = createCore({
  hot: HOT,
  secret: Buffer.from(native.secret),
  load,
  forget: (file) => modules.delete(file),
  manifest,
  actionFile: (dir, file) => native.inside(dir, file),
  async post(url, body, headers, timeout) {
    const r = await ask(url, { method: 'POST', headers, body, signal: AbortSignal.timeout(timeout) });
    if (r.status !== 200) throw new Error('the Krate server answered ' + r.status);
    return r.json();
  },
});

const active = new Map();

/** Resolves once everything that waits now had its turn. */
const turn = () => new Promise((ok) => { const id = native.turn(); turns.set(id, ok); });
const turns = new Map();

async function write(r, chunk) {
  if (!r.ac.signal.aborted && !native.write(r.id, chunk)) await new Promise((ok) => { r.drain = ok; });
}

const bytesOf = (v) => (typeof v === 'string' ? v : K.toBytes(v) || String(v));

async function send(r, response, headOnly) {
  const status = response.status;
  const headers = JSON.stringify([...response.headers]);
  const st = bodyState(response);
  if (headOnly || st.empty || status === 204 || status === 304) {
    if (st.stream) await st.stream.cancel().catch(() => {});
    return native.respond(r.id, status, headers, '');
  }
  if (!st.stream && !st.used) {
    st.used = true;
    return native.respond(r.id, status, headers, st.str !== undefined && !st.bytes ? st.str : bodyBytes(st) || '');
  }
  const reader = response.body.getReader();
  r.ac.signal.addEventListener('abort', () => { reader.cancel().catch(() => {}); });
  let next = await reader.read();
  if (next.done) return native.respond(r.id, status, headers, '');
  // One that is complete already goes out in one piece, with its length.
  const first = bytesOf(next.value), pending = reader.read();
  const settled = await Promise.race([pending, turn()]);
  if (settled && settled.done) return native.respond(r.id, status, headers, first);
  native.open(r.id, status, headers);
  r.open = true;
  await write(r, first);
  for (next = settled || (await pending); !next.done; next = await reader.read()) await write(r, bytesOf(next.value));
  native.end(r.id, '');
}

function json(r, value, status = 200) {
  native.respond(r.id, status, '[["content-type","application/json"]]', JSON.stringify(value));
}

/** The body of a request as it comes. */
function incoming(r) {
  return new ReadableStream({
    pull(c) {
      native.pull(r.id);
      return new Promise((ok) => {
        r.chunk = (data, error) => {
          if (error) c.error(new TypeError(error));
          else if (data) c.enqueue(new Uint8Array(data));
          else c.close();
          ok();
        };
      });
    },
  }, { highWaterMark: 0 });
}

const bodyOf = (r, body) => (body === true ? incoming(r) : new Uint8Array(body || 0));

// The request and response a handler(req, res) of the Pages Router takes.
function nodePair(r, input, body) {
  const url = new URL(input.url, 'http://localhost');
  const req = Object.assign(new Emitter(), {
    method: input.method, url: url.pathname + url.search, headers: Object.fromEntries(input.headers), httpVersion: '1.1',
    async *[Symbol.asyncIterator]() {
      const s = bodyOf(r, body);
      if (!(s instanceof ReadableStream)) { if (s.length) yield Buffer.from(s); return; }
      for await (const c of s) yield Buffer.from(c);
    },
  });
  const cookies = input.headers.get('cookie');
  if (cookies !== null) req.headers.cookie = cookies;
  const { on } = req;
  let flows = false;
  req.on = req.addListener = (type, fn) => {
    Reflect.apply(on, req, [type, fn]);
    if (type === 'data' && !flows) {
      flows = true;
      queueMicrotask(async () => {
        try { for await (const c of req) req.emit('data', c); req.emit('end'); } catch (e) { req.emit('error', e); }
      });
    }
    return req;
  };
  const headers = new Map();
  let tail = Promise.resolve();
  const head = () => {
    if (res.headersSent) return;
    res.headersSent = true;
    const list = [...headers].flatMap(([k, v]) => [].concat(v).map((x) => [k, String(x)]));
    native.open(r.id, res.statusCode, JSON.stringify(list));
    r.open = true;
  };
  const push = (chunk, e) => {
    if (chunk === undefined || chunk === null || chunk === '') return;
    const data = typeof chunk === 'string' && e ? Buffer.from(chunk, e) : bytesOf(chunk);
    tail = tail.then(() => write(r, data));
  };
  const res = Object.assign(new Emitter(), {
    statusCode: 200, headersSent: false, writableEnded: false, finished: false,
    setHeader(k, v) { headers.set(String(k).toLowerCase(), v); return res; },
    getHeader: (k) => headers.get(String(k).toLowerCase()),
    hasHeader: (k) => headers.has(String(k).toLowerCase()),
    removeHeader(k) { headers.delete(String(k).toLowerCase()); },
    getHeaders: () => Object.fromEntries(headers),
    writeHead(code, reason, more) {
      res.statusCode = code;
      for (const [k, v] of Object.entries((typeof reason === 'object' ? reason : more) || {})) res.setHeader(k, v);
      head();
      return res;
    },
    flushHeaders: head,
    write(chunk, e) { head(); push(chunk, typeof e === 'string' ? e : undefined); return true; },
    end(chunk, e) {
      if (res.writableEnded) return res;
      res.writableEnded = res.finished = true;
      if (typeof chunk === 'function') chunk = undefined;
      head();
      push(chunk, typeof e === 'string' ? e : undefined);
      r.finished = tail.then(() => { native.end(r.id, ''); res.emit('finish'); res.emit('close'); });
      r.answered(r.finished);
      return res;
    },
  });
  r.ac.signal.addEventListener('abort', () => { req.emit('close'); res.emit('close'); });
  return { req, res };
}

const parse = (body) => JSON.parse(K.utf8Decode(new Uint8Array(body)));
const OWN = new Set(['x-krate-api-bundle', 'x-krate-api-params', 'x-krate-url', 'x-krate-action-dir', 'x-krate-action-path']);
// Headers of which Node keeps the first.
const ONCE = new Set(['age', 'authorization', 'content-length', 'content-type', 'etag', 'expires', 'from', 'host', 'if-modified-since', 'if-unmodified-since', 'last-modified', 'location', 'max-forwards', 'proxy-authorization', 'referer', 'retry-after', 'server', 'user-agent']);
function split(list) {
  const own = {}, rest = new Headers();
  for (const [k, v] of list) {
    if (OWN.has(k)) own[k] = headerText(v);
    else if (!rest.has(k)) rest.set(k, v);
    // HTTP/2 sends cookies apart.
    else if (k === 'cookie') rest.set(k, rest.get(k) + '; ' + v);
    else if (!ONCE.has(k)) rest.append(k, v);
  }
  return [own, rest];
}

const routes = {
  async '/render'(r, head, body) {
    const line = (frame) => JSON.stringify(frame) + '\n';
    const type = '[["content-type","application/x-ndjson"]]';
    await core.render(parse(body), {
      only(frame) { native.respond(r.id, 200, type, line(frame)); r.whole = true; },
      open() { native.open(r.id, 200, type); r.open = true; },
      // Frames are few and the server reads them as they come.
      frame(frame) { r.tail = Promise.resolve(r.tail).then(() => write(r, line(frame))); },
    });
    await r.tail;
    if (!r.whole) native.end(r.id, '');
  },
  async '/api'(r, head, body) {
    const [own, headers] = split(head.headers);
    const { method } = head;
    const legacy = new Promise((ok) => { r.answered = ok; });
    const input = {
      bundle: own['x-krate-api-bundle'],
      params: JSON.parse(own['x-krate-api-params'] || '{}'),
      url: own['x-krate-url'],
      method,
      headers,
      get body() { return method === 'GET' || method === 'HEAD' ? undefined : bodyOf(r, body); },
      signal: r.ac.signal,
      node: () => nodePair(r, input, body),
    };
    const answer = await core.api(input);
    // It may answer after it returned, as in Node.
    if (!answer) return legacy;
    await send(r, answer.response, method === 'HEAD');
    if (answer.after) answer.after();
  },
  async '/action'(r, head, body) {
    const [own, headers] = split(head.headers);
    const at = { dir: own['x-krate-action-dir'], path: own['x-krate-action-path'], url: own['x-krate-url'] };
    await send(r, await core.action(at, headers, bodyOf(r, body)), false);
  },
  async '/middleware'(r, head, body) { json(r, await core.middleware(parse(body))); },
  async '/middleware-info'(r, head, body) { json(r, await core.middlewareInfo(parse(body).bundle)); },
  async '/auth-info'(r, head, body) { json(r, await core.authInfo(parse(body))); },
  async '/invalidate'(r, head, body) { json(r, core.invalidate(parse(body))); },
};

async function answer(id, route, head, body) {
  const r = { id, ac: new AbortController() };
  active.set(id, r);
  try {
    if (!Object.hasOwn(routes, route)) return json(r, { error: 'not found' }, 404);
    await routes[route](r, JSON.parse(head), body);
  } catch (e) {
    // First: when the memory is used up, this makes room for the rest.
    native.failed(String((e && e.message) || e));
    console.error('[krate] server error:', e);
    if (r.open) native.end(id, String((e && e.message) || e));
    else json(r, { error: 'Internal Server Error' }, 500);
  } finally {
    active.delete(id);
  }
}

// One that cannot even say what went wrong is answered by the server.
const request = (id, route, head, body) => { answer(id, route, head, body).catch(() => native.lost(id)); };

// Fetches of the site's code, as the parts of their answers come in.
const fetches = new Map();
let fetchSeq = 0;
K.streamFetch = (signal, payload, body) => new Promise((ok, fail) => {
  const id = ++fetchSeq;
  let stream = null;
  const over = () => { fetches.delete(id); signal.removeEventListener('abort', abort); };
  const abort = () => {
    over();
    native.fetchCancel(id);
    if (stream) stream.error(signal.reason); else fail(signal.reason);
  };
  let waiting = null;
  const refused = (error) => { const e = new TypeError('fetch failed'); e.cause = new Error(error); return e; };
  fetches.set(id, {
    head(head, error) {
      if (error) { over(); return fail(refused(error)); }
      ok({
        head,
        body: new ReadableStream({
          start(c) { stream = c; },
          pull() { native.fetchPull(id); return new Promise((done) => { waiting = done; }); },
          cancel() { over(); native.fetchCancel(id); },
        }, { highWaterMark: 0 }),
      });
    },
    chunk(data, error) {
      if (error) { over(); const e = new TypeError('terminated'); e.cause = new Error(error); stream.error(e); }
      else if (data) stream.enqueue(new Uint8Array(data));
      else { over(); stream.close(); }
      if (waiting) { waiting(); waiting = null; }
    },
  });
  signal.addEventListener('abort', abort);
  native.fetch(id, payload, body || new Uint8Array(0));
});

function event(kind, id, data, error) {
  if (kind === 'fetch') { const f = fetches.get(id); if (f) f.head(data, error); return; }
  if (kind === 'fetched') { const f = fetches.get(id); if (f) f.chunk(data, error); return; }
  if (kind === 'turn') { const ok = turns.get(id); turns.delete(id); if (ok) ok(null); return; }
  const r = active.get(id);
  if (!r) return;
  if (kind === 'abort') {
    r.ac.abort();
    if (r.drain) r.drain();
    if (r.chunk) r.chunk(null, 'the client went away');
  }
  else if (kind === 'drain') { const ok = r.drain; r.drain = null; if (ok) ok(); }
  else if (kind === 'chunk' && r.chunk) { const take = r.chunk; r.chunk = null; take(data, error); }
}

// In Node a rejection that nobody handles ends the process. Here it is told.
const rejected = new Map();
function rejection(promise, reason, handled) {
  if (handled) rejected.delete(promise);
  else rejected.set(promise, reason);
  return rejected.size;
}
function rejections() {
  for (const reason of rejected.values()) console.error('[krate] unhandled rejection:', reason);
  rejected.clear();
}

const { __krate_timers_next: next, __krate_timers_run: run } = K.need('timers');
native.ready(request, event, next, run, rejection, rejections);
