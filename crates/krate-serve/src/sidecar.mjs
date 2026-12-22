// The Krate server's JavaScript sidecar (Node, Bun or Deno). The Rust host
// starts it, reads the port it listens on from its first stdout line and
// sends it renders of request-time pages, API requests and middleware
// calls. Every request must carry the per-process secret. It exits when the
// host closes its stdin (the host died or stopped it).

import http from 'node:http';
import process from 'node:process';
import { Readable } from 'node:stream';
import { AsyncLocalStorage } from 'node:async_hooks';
import { pathToFileURL } from 'node:url';
import { timingSafeEqual, createHash, createHmac, createCipheriv, createDecipheriv, randomBytes } from 'node:crypto';
import path from 'node:path';
import fs from 'node:fs';
import cluster from 'node:cluster';

const SECRET = Buffer.from(process.env.KRATE_SIDECAR_SECRET || '', 'utf8');
delete process.env.KRATE_SIDECAR_SECRET;
const HOT = process.env.KRATE_SIDECAR_HOT === '1';
const READY = 'KRATE_SIDECAR_READY ';
const WORKERS = Math.max(1, parseInt(process.env.KRATE_SIDECAR_WORKERS || '1', 10) || 1);
const CLUSTERED = WORKERS > 1;

// Clustered (ssr.rendererWorkers, ssr.apiWorkers): the primary forks the
// workers, which share one port handed out round-robin, reports that port
// once, fans cache invalidations out to every worker and restarts a worker
// that dies. It runs nothing else.
if (CLUSTERED && cluster.isPrimary) {
  cluster.schedulingPolicy = cluster.SCHED_RR;
  // Not the primary's stdin: on Windows opening a pipe another process reads
  // blocks. Workers end when the primary does (node:cluster sees to it).
  cluster.setupPrimary({ stdio: ['ignore', 'inherit', 'inherit', 'ipc'] });
  let reported = false;
  const listening = new Set();
  const fork = () => cluster.fork({ KRATE_SIDECAR_SECRET: SECRET.toString('utf8') });
  for (let i = 0; i < WORKERS; i++) fork();
  const broadcasts = new Map();
  const finish = (id) => {
    const b = broadcasts.get(id);
    if (!b || b.remaining.size > 0) return;
    broadcasts.delete(id);
    if (b.origin.isConnected()) b.origin.send({ type: 'krate:bcast-done', id, results: b.results });
  };
  cluster.on('message', (worker, msg) => {
    if (!msg || typeof msg !== 'object') return;
    if (msg.type === 'krate:port' && !reported) {
      // The first burst of requests must have the whole pool available.
      listening.add(worker.id);
      if (listening.size < WORKERS) return;
      reported = true;
      process.stdout.write(READY + JSON.stringify({ port: msg.port }) + '\n');
    } else if (msg.type === 'krate:bcast') {
      const live = Object.values(cluster.workers || {}).filter((w) => w && w.isConnected());
      broadcasts.set(msg.id, { origin: worker, remaining: new Set(live.map((w) => w.id)), results: [] });
      for (const w of live) w.send({ type: 'krate:apply', id: msg.id, payload: msg.payload });
      finish(msg.id);
    } else if (msg.type === 'krate:applied') {
      const b = broadcasts.get(msg.id);
      if (!b) return;
      b.results.push(msg.result);
      b.remaining.delete(worker.id);
      finish(msg.id);
    }
  });
  let stopping = false;
  cluster.on('exit', (worker) => {
    listening.delete(worker.id);
    for (const [id, b] of broadcasts) if (b.remaining.delete(worker.id)) finish(id);
    if (!stopping) fork();
  });
  const stop = () => {
    stopping = true;
    for (const w of Object.values(cluster.workers || {})) if (w) w.kill('SIGTERM');
    setTimeout(() => process.exit(0), 2000).unref();
    cluster.on('exit', () => { if (!Object.keys(cluster.workers || {}).length) process.exit(0); });
  };
  process.stdin.on('end', stop);
  process.stdin.on('error', stop);
  process.stdin.resume();
  process.on('SIGTERM', stop);
  await new Promise(() => {});
}

if (!CLUSTERED) {
  process.stdin.on('end', () => process.exit(0));
  process.stdin.on('error', () => process.exit(0));
  process.stdin.resume();
}

// The runtime bundled into each server bundle finds its stores on
// globalThis under Symbol.for keys (request-context.ts, cache-scope.ts).
const requestStore = new AsyncLocalStorage();
const renderStore = new AsyncLocalStorage();
const revalidateStore = new AsyncLocalStorage();
globalThis[Symbol.for('krate.request.store')] = requestStore;
globalThis[Symbol.for('krate.revalidate.store')] = revalidateStore;
{
  // The runtime creates its cache state lazily; give it the render store
  // as soon as it does.
  const key = Symbol.for('krate.cache.runtime');
  let state = globalThis[key];
  if (state && typeof state === 'object') state.renderStore = renderStore;
  Object.defineProperty(globalThis, key, {
    configurable: true,
    get() { return state; },
    set(v) {
      state = v;
      if (v && typeof v === 'object' && !v.renderStore) v.renderStore = renderStore;
    },
  });
}

function authorized(req) {
  const got = req.headers['x-krate-sidecar'];
  if (typeof got !== 'string' || SECRET.length === 0) return false;
  const b = Buffer.from(got, 'utf8');
  return b.length === SECRET.length && timingSafeEqual(b, SECRET);
}

// What the server offers @krate/auth (packages/auth/src/host.ts). The
// package trusts the internal x-krate-auth-* headers only when this is here:
// every request then came through the server, which removes a client's own.
const HOST_AGENT = new http.Agent({ keepAlive: true, maxSockets: 32 });
function askHost(route, body, timeout) {
  const host = process.env.KRATE_HOST_URL;
  const secret = process.env.KRATE_INTERNAL_SECRET;
  if (!host || !secret) return Promise.reject(new Error('KRATE_HOST_URL is not set'));
  return new Promise((ok, fail) => {
    const data = Buffer.from(JSON.stringify(body));
    const req = http.request(new URL(route, host), {
      method: 'POST',
      agent: HOST_AGENT,
      timeout,
      headers: { 'content-type': 'application/json', 'content-length': data.length, 'x-krate-internal': secret },
    }, (res) => {
      const chunks = [];
      res.on('data', (c) => chunks.push(c));
      res.on('error', fail);
      res.on('end', () => {
        if (res.statusCode !== 200) return fail(new Error('the Krate server answered ' + res.statusCode));
        try { ok(JSON.parse(Buffer.concat(chunks).toString('utf8'))); } catch (e) { fail(e); }
      });
    });
    req.on('timeout', () => req.destroy(new Error('the Krate server did not answer')));
    req.on('error', fail);
    req.end(data);
  });
}

const SESSION_KEY = createHmac('sha256', SECRET).update('krate-auth-session').digest();
function openSession(header, name, raw) {
  const dot = header.indexOf('.');
  if (SECRET.length === 0 || dot === -1) return null;
  const payload = header.slice(0, dot);
  const mac = Buffer.from(header.slice(dot + 1), 'base64url');
  const want = createHmac('sha256', SESSION_KEY).update(payload).digest();
  if (mac.length !== want.length || !timingSafeEqual(mac, want)) return null;
  const s = JSON.parse(Buffer.from(payload, 'base64url').toString('utf8'));
  if (s.name !== name || s.cookie !== createHash('sha256').update(raw).digest('base64url')) return null;
  return { kid: s.kid, claims: s.claims };
}

Object.defineProperty(globalThis, Symbol.for('krate.auth.host'), {
  value: Object.freeze({
    openSession,
    limit: (key, max, window) => askHost('/__krate/internal/auth-limit', { key, max, window }, 2000),
    crypto: (request) => askHost('/__krate/internal/auth-crypto', request, 5000),
  }),
});

// A function that does nothing but hand its request to auth.middleware or an
// auth handler: `(req) => auth.middleware(req)`, as a function or an arrow.
const CALL = String.raw`(?:await\s+)?[\w$]+(?:\.[\w$]+)*\.(?:middleware|GET|POST)\(\s*`;
const FORWARDER = new RegExp(
  String.raw`^(?:async\s+)?(?:function\s*[\w$]*\s*\(\s*([\w$]+)\s*\)\s*\{\s*return\s+${CALL}\1\s*\);?\s*\}`
  + String.raw`|\(?\s*([\w$]+)\s*\)?\s*=>\s*(?:\{\s*return\s+${CALL}\2\s*\);?\s*\}|${CALL}\2\s*\)))$`,
);

// What an @krate/auth middleware or handler enforces, for the server to do
// itself. Null for any other function, which then runs for every request.
async function describeAuth(fn) {
  if (typeof fn !== 'function' || !globalThis[Symbol.for('krate.auth.loaded')]) return null;
  try {
    const describe = fn[Symbol.for('krate.auth.describe')];
    if (typeof describe === 'function') return describe();
    if (!FORWARDER.test(Function.prototype.toString.call(fn))) return null;
    let found = null;
    await fn({ [Symbol.for('krate.auth.probe')]: (d) => { found = d; } });
    return found;
  } catch {
    // It fails the same way for a request, where the error is reported.
    return null;
  }
}

const modules = new Map();
function load(file) {
  const abs = path.resolve(file);
  if (HOT) {
    let v = 0;
    try { v = fs.statSync(abs).mtimeMs; } catch {}
    return import(pathToFileURL(abs).href + '?v=' + v);
  }
  let m = modules.get(abs);
  if (!m) {
    m = import(pathToFileURL(abs).href);
    m.catch(() => modules.delete(abs));
    modules.set(abs, m);
  }
  return m;
}

async function readJSON(req, limit = 8 << 20) {
  const chunks = [];
  let size = 0;
  for await (const c of req) {
    size += c.length;
    if (size > limit) throw new Error('request body too large');
    chunks.push(c);
  }
  return JSON.parse(Buffer.concat(chunks).toString('utf8') || '{}');
}

function parseCookies(header) {
  const jar = new Map();
  for (const part of String(header || '').split(';')) {
    const i = part.indexOf('=');
    if (i <= 0) continue;
    const k = part.slice(0, i).trim();
    if (!k || jar.has(k)) continue;
    let v = part.slice(i + 1).trim();
    if (v.startsWith('"') && v.endsWith('"')) v = v.slice(1, -1);
    try { v = decodeURIComponent(v); } catch {}
    jar.set(k, v);
  }
  return jar;
}

// A record that can also be awaited (Next 15 passes params as a promise).
function thenable(rec) {
  const plain = { ...rec };
  return Object.defineProperty({ ...rec }, 'then', {
    enumerable: false,
    value: (ok) => ok(plain),
  });
}

// What a thrown value means for the response (request-context.ts).
function classify(e) {
  const d = e && typeof e.digest === 'string' ? e.digest : '';
  const msg = e && typeof e.message === 'string' ? e.message : '';
  if ((e && e.__krateNotFound) || d === 'NEXT_NOT_FOUND' || msg === 'NEXT_NOT_FOUND' || d.startsWith('NEXT_HTTP_ERROR_FALLBACK;404')) {
    return { status: 404 };
  }
  if (d === 'NEXT_HTTP_ERROR_FALLBACK;403') return { status: 403 };
  if (d === 'NEXT_HTTP_ERROR_FALLBACK;401') return { status: 401 };
  let location = '';
  if (e && typeof e.__krateRedirect === 'string') location = e.__krateRedirect;
  else if (msg.startsWith('NEXT_REDIRECT:')) location = msg.slice('NEXT_REDIRECT:'.length);
  else if (d.startsWith('NEXT_REDIRECT;')) location = d.split(';')[2] || '';
  if (location) {
    const parts = d.split(';');
    const permanent = (e && e.__krateRedirectStatus === 308) || parts[3] === '308' || parts[3] === '301';
    return { status: permanent ? 308 : 307, location };
  }
  const stack = e && e.stack ? String(e.stack) : '';
  return { status: 500, error: msg || String(e), stack, digest: d || createHash('sha256').update(stack || String(e)).digest('hex').slice(0, 10) };
}

function requestContext(body) {
  const headers = new Headers(body.headers || []);
  let urlPath = body.url || '/';
  if (/^https?:\/\//i.test(urlPath)) {
    try {
      const u = new URL(urlPath);
      urlPath = u.pathname + u.search;
    } catch {}
  }
  return {
    url: urlPath,
    // The pattern of the page ("/blog/[slug]"), for useParams().
    ...(body.route ? { route: body.route } : {}),
    method: body.method || 'GET',
    headers,
    cookies: parseCookies(headers.get('cookie')),
    params: body.params || {},
    searchParams: body.searchParams || {},
  };
}

function makeNextUrl(href) {
  const u = new URL(href);
  u.basePath = '';
  u.clone = () => makeNextUrl(u.href);
  return u;
}

function makeRequestCookies(header) {
  const jar = parseCookies(header);
  return {
    get: (name) => {
      const v = jar.get(name);
      return v === undefined ? undefined : { name, value: v };
    },
    has: (name) => jar.has(name),
    getAll: () => [...jar].map(([name, value]) => ({ name, value })),
  };
}

// The page's metadata and generateMetadata (with its layouts'), resolved
// for this request: tags the host merges into the document head.
async function pageMetadata(mod, ctx, body) {
  const segs = Array.isArray(mod.__krateMetadata) ? mod.__krateMetadata : [];
  if (!segs.some((m) => m && (m.metadata || typeof m.generateMetadata === 'function'))) return '';
  if (typeof mod.__krateResolveMetadata !== 'function') return '';
  const r = await mod.__krateResolveMetadata(
    segs.map((m) => ({ mod: m, file: body.route || '' })),
    { params: ctx.params, searchParams: ctx.searchParams },
  );
  for (const e of r.errors || []) console.error(`[krate] generateMetadata failed in ${e.file}:`, e.error);
  return mod.__krateRenderMetadataTags(r.metadata, r.templates, new URL(body.url).pathname);
}

async function renderOne(mod, id, body, deferred) {
  const scope = { route: body.route || '', tags: new Set(), revalidate: 0, noStore: false };
  const ctx = requestContext(body);
  const props = { params: thenable(ctx.params), searchParams: thenable(ctx.searchParams) };
  // An error page: rendered again without the layouts that fail.
  const errorPage = id === 'page' && body.error && typeof mod.renderError === 'function';
  if (body.error) props.error = body.error;
  try {
    let html = await requestStore.run(ctx, () =>
      renderStore.run(scope, () =>
        Promise.resolve().then(() => {
          if (errorPage) return mod.renderError(props);
          // The page streams its slow <Suspense> boundaries: they come
          // after the page frame, each in a frame of its own.
          if (id === 'page' && deferred && typeof mod.renderStream === 'function') {
            return mod.renderStream(props, { defer: (bid, work) => deferred.push({ id: bid, work }) });
          }
          if (id === 'page') return mod.render(props);
          if (typeof mod.renderHole !== 'function') throw new Error('the server bundle has no hole ' + id);
          return mod.renderHole(id, props);
        }),
      ),
    );
    html = String(html ?? '');
    let head = scope.hints && scope.hints.size ? [...scope.hints].join('') : '';
    if (id === 'page') head = (await requestStore.run(ctx, () => renderStore.run(scope, () => pageMetadata(mod, ctx, body)))) + head;
    if (head) html = '<!--krate-head-->' + head + '<!--/krate-head-->' + html;
    const frame = {
      id,
      html,
      tags: [...scope.tags],
      revalidate: scope.revalidate || 0,
      noStore: !!(scope.noStore || scope.errorCaught),
    };
    if (deferred && deferred.length) frame.defer = deferred.map((d) => d.id);
    return frame;
  } catch (e) {
    const c = classify(e);
    if (c.status === 500) console.error(`[krate] render error in ${body.route || '?'} (${id}, digest ${c.digest}):`, e && e.stack ? e.stack : e);
    return { id, ...c, noStore: true };
  }
}

// A streamed boundary's frame once its content settled.
async function boundaryFrame(d, route) {
  try {
    return { id: d.id, html: String((await d.work) ?? '') };
  } catch (e) {
    const c = classify(e);
    if (c.status === 500) console.error(`[krate] render error in ${route || '?'} (${d.id}, digest ${c.digest}):`, e && e.stack ? e.stack : e);
    return { id: d.id, ...c, noStore: true };
  }
}

async function handleRender(req, res) {
  const body = await readJSON(req);
  const mod = await load(body.bundle);
  const holes = body.holes || [];
  const deferred = [];
  if (holes.length === 1) {
    const frame = await renderOne(mod, holes[0], body, deferred);
    if (!deferred.length) {
      // One hole: one write with its length.
      const line = Buffer.from(JSON.stringify(frame) + '\n');
      res.writeHead(200, { 'content-type': 'application/x-ndjson', 'content-length': String(line.length) });
      return res.end(line);
    }
    res.writeHead(200, { 'content-type': 'application/x-ndjson' });
    if (res.socket && res.socket.setNoDelay) res.socket.setNoDelay(true);
    res.write(JSON.stringify(frame) + '\n');
  } else {
    res.writeHead(200, { 'content-type': 'application/x-ndjson' });
    if (res.socket && res.socket.setNoDelay) res.socket.setNoDelay(true);
    await Promise.all(
      holes.map(async (id) => {
        const frame = await renderOne(mod, id, body, id === 'page' ? deferred : null);
        if (!res.destroyed) res.write(JSON.stringify(frame) + '\n');
      }),
    );
  }
  // The page's streamed boundaries, in completion order.
  await Promise.all(
    deferred.map(async (d) => {
      const frame = await boundaryFrame(d, body.route);
      if (!res.destroyed) res.write(JSON.stringify(frame) + '\n');
    }),
  );
  res.end();
}

// Applies a request's queued revalidations on the host and resolves with
// {paths, tags} (null when nothing was queued). Strict (actions): fails
// when the host cannot be reached or refuses.
async function flushRevalidate(scope, strict = false) {
  if (!scope.paths.length && !scope.tags.length) return null;
  const payload = { paths: scope.paths.slice(), tags: [...new Set(scope.tags)] };
  scope.paths.length = 0;
  scope.tags.length = 0;
  const host = process.env.KRATE_HOST_URL;
  const secret = process.env.KRATE_INTERNAL_SECRET;
  if (!host || !secret) {
    if (strict) throw new Error('revalidatePath()/revalidateTag() need the Krate server: KRATE_HOST_URL is not set');
    return null;
  }
  const r = await fetch(host.replace(/\/$/, '') + '/__krate/internal/revalidate', {
    method: 'POST',
    headers: { 'content-type': 'application/json', 'x-krate-internal': secret },
    body: JSON.stringify(payload),
  });
  const text = await r.text();
  if (!r.ok && strict) throw new Error('revalidation failed: host answered ' + r.status + ' ' + text);
  let out = null;
  try { out = JSON.parse(text); } catch {}
  for (const s of (out && out.skipped) || []) console.warn(`[krate] revalidation skipped for ${s.target}: ${s.reason}`);
  return payload;
}

const METHODS = ['GET', 'HEAD', 'POST', 'PUT', 'PATCH', 'DELETE', 'OPTIONS'];

function sendJSON(res, status, value, extra = {}) {
  const body = Buffer.from(JSON.stringify(value));
  res.writeHead(status, { 'content-type': 'application/json', 'content-length': String(body.length), ...extra });
  res.end(body);
}

async function sendResponse(res, response, headOnly) {
  const headers = {};
  for (const [k, v] of response.headers) {
    if (k === 'set-cookie') continue;
    headers[k] = v;
  }
  const cookies = typeof response.headers.getSetCookie === 'function' ? response.headers.getSetCookie() : [];
  if (cookies.length) headers['set-cookie'] = cookies;
  const head = () => res.writeHead(response.status, response.statusText || undefined, headers);
  if (headOnly || !response.body || response.status === 204 || response.status === 304) {
    if (response.body) await response.body.cancel().catch(() => {});
    head();
    return res.end();
  }
  const reader = response.body.getReader();
  res.on('close', () => { reader.cancel().catch(() => {}); });
  const chunk = (v) => (typeof v === 'string' ? Buffer.from(v) : Buffer.from(v));
  let r = await reader.read();
  if (r.done) {
    head();
    return res.end();
  }
  if (!('content-length' in headers)) {
    // A body that is already complete (Response.json, a string) ends in
    // microtasks: send it in one write with its length. One still being
    // produced streams from the next macrotask on.
    const first = chunk(r.value);
    const pending = reader.read();
    const settled = await Promise.race([pending, new Promise((ok) => setImmediate(ok, null))]);
    if (settled && settled.done) {
      headers['content-length'] = String(first.length);
      head();
      return res.end(first);
    }
    head();
    if (!res.write(first)) await new Promise((ok) => res.once('drain', ok));
    r = settled || (await pending);
  } else {
    head();
  }
  for (; !r.done; r = await reader.read()) {
    if (!res.write(chunk(r.value))) await new Promise((ok) => res.once('drain', ok));
  }
  res.end();
}

// Pages Router style helpers for handler(req, res).
function nodeHelpers(req, res, params, url) {
  req.query = { ...Object.fromEntries(url.searchParams), ...params };
  req.cookies = Object.fromEntries(parseCookies(req.headers.cookie));
  res.status = (code) => { res.statusCode = code; return res; };
  res.json = (v) => { if (!res.getHeader('content-type')) res.setHeader('content-type', 'application/json'); res.end(JSON.stringify(v)); return res; };
  res.send = (v) => {
    if (v !== null && typeof v === 'object' && !Buffer.isBuffer(v)) return res.json(v);
    res.end(v);
    return res;
  };
  res.redirect = (a, b) => {
    const [code, loc] = typeof a === 'number' ? [a, b] : [307, a];
    res.statusCode = code;
    res.setHeader('location', loc);
    res.end();
    return res;
  };
}

// The server percent-encodes paths and params: headers carry ASCII only.
const headerText = (v) => decodeURIComponent(String(v || ''));

async function handleAPI(req, res) {
  const bundle = headerText(req.headers['x-krate-api-bundle']);
  const params = JSON.parse(headerText(req.headers['x-krate-api-params']) || '{}');
  const url = new URL(headerText(req.headers['x-krate-url']) || req.url, 'http://localhost');
  const mod = await load(bundle);
  const method = req.method.toUpperCase();
  const exported = METHODS.filter((m) => typeof mod[m] === 'function');
  let fn = mod[method];
  if (!fn && method === 'HEAD') fn = mod.GET;
  const legacy = !fn && typeof mod.default === 'function' ? mod.default : null;
  if (!fn && legacy && legacy.length <= 1) fn = legacy;
  if (!fn && !legacy) {
    const allow = [...new Set([...exported, ...(exported.includes('GET') ? ['HEAD'] : []), 'OPTIONS'])].join(', ');
    if (method === 'OPTIONS') {
      res.writeHead(204, { allow });
      return res.end();
    }
    return sendJSON(res, 405, { error: 'Method Not Allowed' }, { allow, 'cache-control': 'no-store' });
  }
  const scope = { kind: 'api', paths: [], tags: [], after: [] };
  for (const k of ['x-krate-sidecar', 'x-krate-api-bundle', 'x-krate-api-params', 'x-krate-url']) delete req.headers[k];
  if (!fn) {
    nodeHelpers(req, res, params, url);
    const end = res.end.bind(res);
    res.end = (...args) => {
      flushRevalidate(scope).then(() => end(...args), (e) => {
        console.error('[krate] API route revalidation failed:', e);
        end(...args);
      });
      return res;
    };
    await revalidateStore.run(scope, () => legacy(req, res));
    return;
  }
  const headers = new Headers();
  for (const [k, v] of Object.entries(req.headers)) {
    if (Array.isArray(v)) for (const x of v) headers.append(k, x);
    else if (v !== undefined) headers.append(k, v);
  }
  const ac = new AbortController();
  res.on('close', () => { if (!res.writableEnded) ac.abort(); });
  const hasBody = method !== 'GET' && method !== 'HEAD';
  const request = new Request(url.href, {
    method,
    headers,
    body: hasBody ? Readable.toWeb(req) : undefined,
    duplex: hasBody ? 'half' : undefined,
    signal: ac.signal,
  });
  request.nextUrl = makeNextUrl(url.href);
  request.cookies = makeRequestCookies(headers.get('cookie'));
  const apiActionCtx = actionContext(request, '', url.pathname);
  const ctx = {
    url: url.href,
    method,
    headers,
    cookies: parseCookies(headers.get('cookie')),
    params,
    searchParams: Object.fromEntries(url.searchParams),
  };
  let response;
  try {
    response = await ACTION_STORE.run(apiActionCtx, () =>
      revalidateStore.run(scope, () =>
        requestStore.run(ctx, () => fn(request, { params: thenable(params) })),
      ),
    );
  } catch (e) {
    const c = classify(e);
    if (c.status === 307 || c.status === 308) {
      const h = new Headers({ location: c.location || '/', 'cache-control': 'no-store' });
      for (const sc of apiActionCtx.setCookies) h.append('set-cookie', sc);
      response = new Response(null, { status: c.status, headers: h });
    } else if (c.status === 404 || c.status === 403 || c.status === 401) {
      const h = new Headers({ 'cache-control': 'no-store' });
      for (const sc of apiActionCtx.setCookies) h.append('set-cookie', sc);
      response = new Response(FALLBACK_LABEL[c.status] || '', { status: c.status, headers: h });
    } else {
      throw e;
    }
  }
  await flushRevalidate(scope);
  if (!(response instanceof Response)) {
    response = response === undefined || response === null
      ? new Response(null, { status: 204 })
      : Response.json(response);
  }
  if (apiActionCtx.setCookies.length > 0) {
    const merged = new Headers(response.headers);
    for (const sc of apiActionCtx.setCookies) merged.append('set-cookie', sc);
    response = new Response(response.body, {
      status: response.status,
      statusText: response.statusText,
      headers: merged,
    });
  }
  await sendResponse(res, response, method === 'HEAD');
  for (const task of scope.after) {
    Promise.resolve().then(task).catch((e) => console.error('[krate] after() task failed:', e));
  }
}

function middlewareFunction(mod) {
  return typeof mod.middleware === 'function' ? mod.middleware : typeof mod.default === 'function' ? mod.default : null;
}

async function middlewareInfo(file) {
  const mod = await load(file);
  let matcher = mod.config && mod.config.matcher;
  if (typeof matcher === 'string') matcher = [matcher];
  if (!Array.isArray(matcher)) matcher = null;
  else matcher = matcher.map((m) => (typeof m === 'string' ? m : m && m.source)).filter(Boolean);
  return { matcher, auth: HOT ? null : await describeAuth(middlewareFunction(mod)) };
}

async function handleMiddleware(req, res) {
  const body = await readJSON(req);
  const mod = await load(body.bundle);
  const fn = middlewareFunction(mod);
  if (!fn) return sendJSON(res, 200, { action: 'error', error: 'the middleware module exports no middleware function' });
  const request = new Request(body.url, { method: body.method || 'GET', headers: new Headers(body.headers || []) });
  request.nextUrl = makeNextUrl(body.url);
  request.cookies = makeRequestCookies(request.headers.get('cookie'));
  let result;
  try {
    result = await fn(request, { waitUntil() {} });
  } catch (e) {
    console.error('[krate] middleware error:', e);
    return sendJSON(res, 200, { action: 'error', error: (e && e.message) || String(e) });
  }
  if (!result) return sendJSON(res, 200, { action: 'next', headers: [] });
  const headers = [];
  const requestHeaders = [];
  let rewrite = '';
  let next = false;
  for (const [k, v] of result.headers) {
    if (k === 'x-middleware-next') next = true;
    else if (k === 'x-middleware-rewrite') rewrite = v;
    else if (k.startsWith('x-middleware-request-')) requestHeaders.push([k.slice('x-middleware-request-'.length), v]);
    else if (k === 'x-middleware-override-headers' || k.startsWith('x-middleware-')) continue;
    else if (k === 'set-cookie') continue;
    else headers.push([k, v]);
  }
  const cookies = typeof result.headers.getSetCookie === 'function' ? result.headers.getSetCookie() : [];
  for (const c of cookies) headers.push(['set-cookie', c]);
  if (rewrite) return sendJSON(res, 200, { action: 'rewrite', url: rewrite, headers, requestHeaders });
  if (next) return sendJSON(res, 200, { action: 'next', headers, requestHeaders });
  const location = result.headers.get('location');
  if (result.status >= 300 && result.status < 400 && location) {
    return sendJSON(res, 200, { action: 'redirect', status: result.status, location, headers });
  }
  const text = result.body ? Buffer.from(await result.arrayBuffer()).toString('base64') : '';
  return sendJSON(res, 200, { action: 'respond', status: result.status, headers, body: text });
}

// Drops this process's cached data and, in development, modules.
function invalidateLocal(body) {
  const state = globalThis[Symbol.for('krate.cache.runtime')];
  let dataEntries = 0;
  if (state && typeof state.invalidate === 'function') {
    dataEntries = state.invalidate({ tags: body.tags || [] }).dataEntries || 0;
  }
  if (HOT && Array.isArray(body.bundles)) for (const b of body.bundles) modules.delete(b);
  return { dataEntries };
}

// Clustered, an invalidation reaches every worker through the primary.
let bcastSeq = 0;
const bcastWaiters = new Map();
if (CLUSTERED && cluster.isWorker) {
  process.on('message', (msg) => {
    if (!msg || typeof msg !== 'object') return;
    if (msg.type === 'krate:apply') {
      let result;
      try { result = invalidateLocal(msg.payload || {}); } catch (e) { result = { error: String((e && e.message) || e) }; }
      process.send({ type: 'krate:applied', id: msg.id, result });
    } else if (msg.type === 'krate:bcast-done') {
      const done = bcastWaiters.get(msg.id);
      if (done) { bcastWaiters.delete(msg.id); done(msg.results || []); }
    }
  });
}

async function handleInvalidate(req, res) {
  const body = await readJSON(req);
  if (!(CLUSTERED && cluster.isWorker)) return sendJSON(res, 200, invalidateLocal(body));
  const id = process.pid + '-' + ++bcastSeq;
  const results = await new Promise((ok) => {
    bcastWaiters.set(id, ok);
    process.send({ type: 'krate:bcast', id, payload: body });
  });
  const dataEntries = results.reduce((n, r) => n + ((r && r.dataEntries) || 0), 0);
  sendJSON(res, 200, { dataEntries, workers: results.length });
}

// Server actions (Go's action_sidecar.go). The host guards the endpoint
// (method, same origin, body limit, return path) and names the actions
// directory; this runs the action and answers in the wire format of
// guides/server-actions.md:
//   request   application/json {"args":[...]}, or form fields with the
//             leading arguments as JSON in "__krate_args" (field or query)
//             and the FormData last
//   response  fetch mode (x-krate-action: fetch): 200 {"ok":true,"result",
//             "redirect"?,"revalidated"?} or {"ok":false,"error":{message,
//             digest?}}; a native form post: 303 to the redirect, the
//             X-Krate-Return path or "/", with returned state in a sealed
//             krate_flash cookie.
const ACTION_STORE = new AsyncLocalStorage();
globalThis[Symbol.for('krate.action.store')] = ACTION_STORE;
const FLASH_KEY = process.env.KRATE_FLASH_SECRET || process.env.KRATE_INTERNAL_SECRET || '';
const actionManifests = new Map();
const actionsChecked = new Set();
let tokenKey = null;

function actionManifest(dir) {
  const file = path.join(dir, 'manifest.json');
  let st;
  try { st = fs.statSync(file); } catch { return { actions: [] }; }
  const hit = actionManifests.get(dir);
  if (hit && hit.mtime === st.mtimeMs) return hit.manifest;
  let manifest = { actions: [] };
  try { manifest = JSON.parse(fs.readFileSync(file, 'utf8')); } catch {}
  actionManifests.set(dir, { mtime: st.mtimeMs, manifest });
  tokenKey = null;
  return manifest;
}

function httpFallback(e) {
  if (!e || typeof e !== 'object') return 0;
  const d = e.digest;
  if (d === 'NEXT_NOT_FOUND' || d === 'NEXT_HTTP_ERROR_FALLBACK;404' || e.__krateNotFound === true) return 404;
  if (d === 'NEXT_HTTP_ERROR_FALLBACK;403' || e.__krateHTTPStatus === 403) return 403;
  if (d === 'NEXT_HTTP_ERROR_FALLBACK;401' || e.__krateHTTPStatus === 401) return 401;
  return 0;
}
const FALLBACK_LABEL = { 401: 'Unauthorized', 403: 'Forbidden', 404: 'Not Found' };

function actionHeaders(type, cookies) {
  const h = new Headers({ 'content-type': type, 'cache-control': 'no-store' });
  for (const c of cookies || []) h.append('set-cookie', c);
  return h;
}
function actionFail(status, message, digest, cookies) {
  const error = { message };
  if (digest) error.digest = digest;
  return new Response(JSON.stringify({ ok: false, error }), { status, headers: actionHeaders('application/json', cookies) });
}

function safeActionRedirect(value) {
  if (typeof value !== 'string') return '';
  const to = value.trim();
  if (!to || to[0] !== '/' || to[1] === '/' || to.includes('\\') || /[\u0000-\u001F\u007F]/.test(to)) return '';
  return to;
}
function safeExternalRedirect(value) {
  if (typeof value !== 'string' || /[\u0000-\u001F\u007F\\]/.test(value)) return '';
  try {
    const u = new URL(value.trim());
    return u.protocol === 'https:' || u.protocol === 'http:' ? u.href : '';
  } catch { return ''; }
}
// A path or an absolute URL, as Next's redirect() takes. A URL on the
// request's host becomes its path; another origin is followed only when
// redirect() named it (thrown), never from a returned value.
function actionRedirectTarget(value, host, thrown) {
  if (typeof value !== 'string') return { to: '', external: false };
  const v = value.trim();
  if (!/^https?:\/\//i.test(v)) return { to: safeActionRedirect(v), external: false };
  let u;
  try { u = new URL(v); } catch { return { to: '', external: false }; }
  const own = String(host || '').split(',')[0].trim().toLowerCase();
  if (own && u.host.toLowerCase() === own) return { to: safeActionRedirect(u.pathname + u.search + u.hash), external: false };
  return thrown ? { to: safeExternalRedirect(v), external: true } : { to: '', external: false };
}

const COOKIE_NAME = /^[!#$%&'*+\-.^_`|~0-9A-Za-z]+$/;
function serializeCookie(name, value, opts) {
  const o = opts || {};
  if (!COOKIE_NAME.test(name)) throw new TypeError('invalid cookie name: ' + name);
  let s = name + '=' + encodeURIComponent(String(value));
  const p = o.path === undefined ? '/' : String(o.path);
  if (p && !/[;\r\n]/.test(p)) s += '; Path=' + p;
  if (o.domain && !/[;\r\n]/.test(String(o.domain))) s += '; Domain=' + o.domain;
  if (typeof o.maxAge === 'number' && isFinite(o.maxAge)) s += '; Max-Age=' + Math.floor(o.maxAge);
  if (o.expires instanceof Date) s += '; Expires=' + o.expires.toUTCString();
  if (o.httpOnly !== false) s += '; HttpOnly';
  const same = o.sameSite === undefined ? 'Lax' : o.sameSite;
  const sameText = same ? (same === true ? 'Strict' : String(same).replace(/[^A-Za-z]/g, '')) : '';
  if (o.secure || sameText.toLowerCase() === 'none') s += '; Secure';
  if (sameText) s += '; SameSite=' + sameText;
  return s;
}

function isHTTPS(headers) {
  return String(headers.get('x-forwarded-proto') || '').split(',')[0].trim().toLowerCase() === 'https';
}

// "f1." + base64url(iv + ciphertext + tag), AES-256-GCM under
// SHA-256("krate-flash-seal\0" + key), "krate-flash" as associated data:
// the host opens it with the same key.
function sealFlash(json) {
  if (!FLASH_KEY) return Buffer.from(json).toString('base64url');
  const key = createHash('sha256').update('krate-flash-seal\0' + FLASH_KEY).digest();
  const iv = randomBytes(12);
  const cipher = createCipheriv('aes-256-gcm', key, iv);
  cipher.setAAD(Buffer.from('krate-flash'));
  const body = Buffer.concat([cipher.update(json, 'utf8'), cipher.final()]);
  return 'f1.' + Buffer.concat([iv, body, cipher.getAuthTag()]).toString('base64url');
}

function actionContext(req, id, urlPath) {
  const jar = parseCookies(req.headers.get('cookie'));
  const setCookies = [];
  const https = isHTTPS(req.headers);
  const withSecure = (o) => Object.assign({}, o, { secure: o && o.secure !== undefined ? o.secure : https });
  const cookies = {
    get(name) { return jar.get(name); },
    getAll() { return Array.from(jar, ([name, value]) => ({ name, value })); },
    has(name) { return jar.has(name); },
    set(name, value, o) { setCookies.push(serializeCookie(name, value, withSecure(o))); jar.set(name, String(value)); },
    delete(name, o) { setCookies.push(serializeCookie(name, '', withSecure(Object.assign({}, o, { maxAge: 0 })))); jar.delete(name); },
  };
  return { actionId: id, url: urlPath, method: 'POST', headers: req.headers, cookies, setCookies };
}

function decodeSealedValue(v) {
  if (Array.isArray(v)) return v.map(decodeSealedValue);
  if (v && typeof v === 'object') {
    if (typeof v.$ === 'string') {
      if (v.$ === 'u') return undefined;
      if (v.$ === 'n') return BigInt(v.v);
      if (v.$ === 'd') return v.v === null ? new Date(NaN) : new Date(v.v);
      if (v.$ === 'r') return new RegExp(v.s, v.f);
      if (v.$ === 'url') return new URL(v.v);
      if (v.$ === 'sp') return new URLSearchParams(v.v);
      if (v.$ === 'm') return new Map(v.v.map(([ek, ev]) => [decodeSealedValue(ek), decodeSealedValue(ev)]));
      if (v.$ === 's') return new Set(v.v.map(decodeSealedValue));
      if (v.$ === 'e') {
        const err = new Error(v.m || '');
        if (v.n) err.name = v.n;
        if (v.p) for (const k of Object.keys(v.p)) err[k] = decodeSealedValue(v.p[k]);
        return err;
      }
      if (v.$ === 'tm') {
        const T = globalThis.Temporal && globalThis.Temporal[v.t];
        return T && typeof T.from === 'function' ? T.from(v.v) : v.v;
      }
      if (v.$ === 'o') {
        const out = {};
        for (const k of Object.keys(v.v)) out[k] = decodeSealedValue(v.v[k]);
        return out;
      }
    }
    const out = {};
    for (const k of Object.keys(v)) out[k] = decodeSealedValue(v[k]);
    return out;
  }
  return v;
}

// A "k1." token: arguments an action was bound to on the server, sealed
// with the action key and authenticated against the action id.
function openSealedToken(token, entry, dir) {
  if (typeof token !== 'string' || !token.startsWith('k1.')) throw new Error('missing token');
  if (!tokenKey) {
    const secret = process.env.KRATE_ACTION_SECRET || actionManifest(dir).key || '';
    if (!secret) throw new Error('no action encryption key');
    tokenKey = createHash('sha256').update('krate-inline-action\0' + secret).digest();
  }
  const buf = Buffer.from(token.slice(3), 'base64url');
  if (buf.length < 12 + 16) throw new Error('truncated token');
  const d = createDecipheriv('aes-256-gcm', tokenKey, buf.subarray(0, 12));
  d.setAAD(Buffer.from(entry.id));
  d.setAuthTag(buf.subarray(-16));
  const values = JSON.parse(Buffer.concat([d.update(buf.subarray(12, -16)), d.final()]).toString('utf8'));
  if (!Array.isArray(values)) throw new Error('token does not match the action');
  return values.map(decodeSealedValue);
}

function describeValue(v) {
  if (v === null) return 'null';
  if (Array.isArray(v)) return 'an array';
  return v === undefined ? 'undefined' : 'a ' + typeof v;
}

function leadingArgs(raw) {
  if (raw == null || raw === '') return [];
  try {
    const v = JSON.parse(String(raw));
    return Array.isArray(v) ? v : [];
  } catch {
    return null;
  }
}

async function runAction(req, dir, urlPath, search) {
  let id = '';
  try { id = decodeURIComponent(urlPath.slice('/__krate/action/'.length)); } catch {}
  const manifest = actionManifest(dir);
  const entry = (manifest.actions || []).find((a) => a.id === id);
  if (!entry) return actionFail(404, 'Server action not found');
  const file = path.join(dir, entry.file || '');
  if (!file.startsWith(dir + path.sep)) return actionFail(404, 'Server action not found');
  const mod = await load(file);
  if (!actionsChecked.has(file)) {
    // An export built by a wrapper can only be judged once loaded.
    actionsChecked.add(file);
    for (const a of manifest.actions || []) {
      if (a.file !== entry.file) continue;
      const v = a.export === 'default' ? mod.default : mod[a.export];
      if (typeof v !== 'function') console.error(`[krate] ${a.source || a.file}: export "${a.export}" is not a function (got ${describeValue(v)}). Every export of a "use server" module must be a function; a wrapper such as createAction(...) must return one.`);
    }
  }
  const fn = entry.export === 'default' ? mod.default : mod[entry.export];
  if (typeof fn !== 'function') {
    const what = `Server action export "${entry.export}" of ${entry.source || entry.file} is not a function (got ${describeValue(mod[entry.export])})`;
    console.error('[krate] ' + what + '. Every export of a "use server" module must be a function.');
    return actionFail(500, HOT ? what : 'Server action failed');
  }
  const fetchMode = String(req.headers.get('x-krate-action') || '') === 'fetch';
  const query = new URLSearchParams(search || '');
  let args;
  try {
    if (String(req.headers.get('content-type') || '').includes('application/json')) {
      const payload = await req.json();
      args = payload && Array.isArray(payload.args) ? payload.args : [];
    } else {
      const fd = await req.formData();
      let raw = fd.get('__krate_args');
      fd.delete('__krate_args');
      if (raw == null) raw = query.get('__krate_args');
      args = leadingArgs(raw);
      if (args === null) throw new Error('bad __krate_args');
      args.push(fd);
    }
  } catch {
    return actionFail(400, 'Invalid server action request body');
  }
  // A hoisted inline action: its closed-over values arrive sealed, as the
  // first leading argument (or in the URL query for fetch calls).
  if (entry.inline && Array.isArray(entry.captures) && entry.captures.length > 0) {
    let token = typeof args[0] === 'string' && args[0].startsWith('k1.') ? args.shift() : null;
    if (!token) {
      const q = leadingArgs(query.get('__krate_args'));
      if (q && typeof q[0] === 'string' && q[0].startsWith('k1.')) token = q[0];
    }
    try {
      const values = openSealedToken(token, entry, dir);
      if (values.length !== entry.captures.length) throw new Error('closure token does not match the action');
      args.unshift(...values);
    } catch (e) {
      console.error(`[krate] rejected closure data for server action ${entry.source || id}: ${(e && e.message) || e}`);
      return actionFail(400, 'Invalid server action request');
    }
  }
  // Arguments bound on the server arrive sealed in the URL, never in the
  // body, so a client cannot choose them.
  const bound = query.get('__krate_bound');
  if (bound !== null) {
    try {
      if (entry.inline) throw new Error('an inline action has no bound arguments');
      args.unshift(...openSealedToken(bound, entry, dir));
    } catch (e) {
      console.error(`[krate] rejected bound arguments for server action ${entry.source || id}: ${(e && e.message) || e}`);
      return actionFail(400, 'Invalid server action request');
    }
  }
  const ctx = actionContext(req, id, urlPath);
  const scope = { kind: 'action', paths: [], tags: [], after: [] };
  const rctx = {
    url: req.url,
    method: 'POST',
    headers: req.headers,
    cookies: parseCookies(req.headers.get('cookie')),
    params: {},
    searchParams: Object.fromEntries(query),
  };
  let result;
  let redirect = '';
  let external = false;
  let thrown = false;
  let failure = null;
  let fallback = 0;
  try {
    result = await revalidateStore.run(scope, () => requestStore.run(rctx, () => ACTION_STORE.run(ctx, () => fn(...args))));
  } catch (e) {
    if (e && typeof e.__krateRedirect === 'string') { redirect = e.__krateRedirect; external = e.__krateRedirectExternal === true; thrown = true; }
    else if (e && typeof e.digest === 'string' && e.digest.startsWith('NEXT_REDIRECT;')) { redirect = e.digest.split(';')[2] || ''; thrown = true; }
    else if ((fallback = httpFallback(e))) failure = null;
    else failure = e === undefined ? new Error('undefined') : e;
  }
  // Revalidations apply before the response, also when the action failed
  // after queueing them: the next render reads the new data.
  let revalidation = null;
  try {
    revalidation = await flushRevalidate(scope, true);
  } catch (e) {
    if (!failure) failure = e;
  }
  if (!redirect && result && typeof result === 'object' && typeof result.redirect === 'string') redirect = result.redirect;
  const host = req.headers.get('x-forwarded-host') || req.headers.get('host');
  if (external) redirect = safeExternalRedirect(redirect);
  else ({ to: redirect, external } = actionRedirectTarget(redirect, host, thrown));
  if (fallback && !failure) {
    const label = FALLBACK_LABEL[fallback];
    if (fetchMode) return actionFail(fallback, label, undefined, ctx.setCookies);
    const h = actionHeaders('text/plain; charset=utf-8', ctx.setCookies);
    h.set('x-krate-fallback', String(fallback));
    return new Response(fallback + ' ' + label + '\n', { status: fallback, headers: h });
  }
  let body = '';
  if (!failure && fetchMode) {
    const envelope = { ok: true, result: result === undefined ? null : result };
    if (redirect) envelope.redirect = redirect;
    if (redirect && external) envelope.external = true;
    if (revalidation) {
      envelope.revalidated = true;
      envelope.revalidation = revalidation;
    }
    try { body = JSON.stringify(envelope); } catch (e) { failure = e; }
  }
  if (failure) {
    const digest = randomBytes(6).toString('hex');
    console.error(`[krate] server action ${entry.export} (${entry.source || id}) failed, digest ${digest}:`, failure);
    const message = HOT ? String((failure && failure.message) || failure) : 'Server action failed';
    if (fetchMode) return actionFail(500, message, digest, ctx.setCookies);
    return new Response('Server action failed (digest ' + digest + ')\n', { status: 500, headers: actionHeaders('text/plain; charset=utf-8', ctx.setCookies) });
  }
  if (fetchMode) return new Response(body, { status: 200, headers: actionHeaders('application/json', ctx.setCookies) });
  const headers = actionHeaders('text/plain; charset=utf-8', ctx.setCookies);
  headers.set('location', redirect || req.headers.get('x-krate-return') || '/');
  // Returned state would be lost across the 303: a short-lived sealed
  // cookie carries it to the next page, which renders it for the form.
  if (!redirect && result !== undefined) {
    try {
      const json = JSON.stringify({ a: id, r: result });
      if ((Buffer.byteLength(json) * 4) / 3 <= 3000) headers.append('set-cookie', 'krate_flash=' + sealFlash(json) + '; Path=/; Max-Age=60; HttpOnly; SameSite=Lax' + (isHTTPS(req.headers) ? '; Secure' : ''));
      else console.warn(`[krate] action ${entry.export} returned state too large to carry across the redirect; it is not shown after a no-JS submit`);
    } catch {}
  }
  return new Response(null, { status: 303, headers });
}

async function handleAction(req, res) {
  const dir = path.resolve(headerText(req.headers['x-krate-action-dir']));
  const urlPath = headerText(req.headers['x-krate-action-path']);
  const url = new URL(headerText(req.headers['x-krate-url']) || urlPath, 'http://localhost');
  const chunks = [];
  for await (const c of req) chunks.push(c);
  const headers = new Headers();
  for (const [k, v] of Object.entries(req.headers)) {
    if (v === undefined || k === 'x-krate-sidecar' || k === 'x-krate-action-dir' || k === 'x-krate-action-path' || k === 'x-krate-url') continue;
    headers.set(k, Array.isArray(v) ? v.join(k === 'cookie' ? '; ' : ', ') : v);
  }
  const host = headers.get('host') || 'localhost';
  const request = new Request('http://' + host + url.pathname + url.search, { method: 'POST', headers, body: Buffer.concat(chunks) });
  const response = await runAction(request, dir, urlPath, url.search);
  const out = {};
  response.headers.forEach((v, k) => { if (k !== 'set-cookie') out[k] = v; });
  const cookies = response.headers.getSetCookie();
  if (cookies.length) out['set-cookie'] = cookies;
  const body = Buffer.from(await response.arrayBuffer());
  out['content-length'] = String(body.length);
  res.writeHead(response.status, out);
  res.end(body);
}

const server = http.createServer(async (req, res) => {
  try {
    if (!authorized(req)) {
      res.writeHead(403, { 'content-type': 'text/plain; charset=utf-8' });
      return res.end('forbidden');
    }
    const route = req.url.split('?')[0];
    if (route === '/render' && req.method === 'POST') return await handleRender(req, res);
    if (route === '/api') return await handleAPI(req, res);
    if (route === '/action' && req.method === 'POST') return await handleAction(req, res);
    if (route === '/middleware' && req.method === 'POST') return await handleMiddleware(req, res);
    if (route === '/middleware-info' && req.method === 'POST') {
      const body = await readJSON(req);
      return sendJSON(res, 200, await middlewareInfo(body.bundle));
    }
    if (route === '/auth-info' && req.method === 'POST') {
      const mod = await load((await readJSON(req)).bundle);
      return sendJSON(res, 200, { auth: await describeAuth(mod.POST || mod.GET) });
    }
    if (route === '/invalidate' && req.method === 'POST') return await handleInvalidate(req, res);
    sendJSON(res, 404, { error: 'not found' });
  } catch (e) {
    console.error('[krate] sidecar error:', e);
    if (res.headersSent) return res.destroy(e);
    sendJSON(res, 500, { error: 'Internal Server Error' });
  }
});
server.keepAliveTimeout = 60_000;
server.listen(0, '127.0.0.1', () => {
  const port = server.address().port;
  if (CLUSTERED) process.send({ type: 'krate:port', port });
  else process.stdout.write(READY + JSON.stringify({ port }) + '\n');
});
process.on('SIGTERM', () => {
  server.close(() => process.exit(0));
  setTimeout(() => process.exit(0), 2000).unref();
});
