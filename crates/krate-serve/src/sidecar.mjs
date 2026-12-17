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
import { timingSafeEqual } from 'node:crypto';
import fs from 'node:fs';

const SECRET = Buffer.from(process.env.KRATE_SIDECAR_SECRET || '', 'utf8');
delete process.env.KRATE_SIDECAR_SECRET;
const HOT = process.env.KRATE_SIDECAR_HOT === '1';
const READY = 'KRATE_SIDECAR_READY ';

process.stdin.on('end', () => process.exit(0));
process.stdin.on('error', () => process.exit(0));
process.stdin.resume();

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

const modules = new Map();
function load(file) {
  if (HOT) {
    let v = 0;
    try { v = fs.statSync(file).mtimeMs; } catch {}
    return import(pathToFileURL(file).href + '?v=' + v);
  }
  let m = modules.get(file);
  if (!m) {
    m = import(pathToFileURL(file).href);
    m.catch(() => modules.delete(file));
    modules.set(file, m);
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
  return { status: 500, error: msg || String(e), stack: e && e.stack ? String(e.stack) : '' };
}

function requestContext(body) {
  return {
    url: body.url,
    method: body.method || 'GET',
    headers: new Headers(body.headers || []),
    cookies: parseCookies((body.headers || []).find(([k]) => k.toLowerCase() === 'cookie')?.[1]),
    params: body.params || {},
    searchParams: body.searchParams || {},
  };
}

async function renderOne(mod, id, body) {
  const scope = { route: body.route || '', tags: new Set(), revalidate: 0, noStore: false };
  const ctx = requestContext(body);
  const props = { params: thenable(ctx.params), searchParams: thenable(ctx.searchParams) };
  try {
    let html = await requestStore.run(ctx, () =>
      renderStore.run(scope, () =>
        Promise.resolve().then(() => {
          if (id === 'page') return mod.render(props);
          if (typeof mod.renderHole !== 'function') throw new Error('the server bundle has no hole ' + id);
          return mod.renderHole(id, props);
        }),
      ),
    );
    html = String(html ?? '');
    if (scope.hints && scope.hints.size) html = '<!--krate-head-->' + [...scope.hints].join('') + '<!--/krate-head-->' + html;
    return {
      id,
      html,
      tags: [...scope.tags],
      revalidate: scope.revalidate || 0,
      noStore: !!(scope.noStore || scope.errorCaught),
    };
  } catch (e) {
    const c = classify(e);
    if (c.status === 500) console.error(`[krate] render error in ${body.route || '?'} (${id}):`, e);
    return { id, ...c, noStore: true };
  }
}

async function handleRender(req, res) {
  const body = await readJSON(req);
  const mod = await load(body.bundle);
  const holes = body.holes || [];
  if (holes.length === 1) {
    // One hole: one write with its length.
    const line = Buffer.from(JSON.stringify(await renderOne(mod, holes[0], body)) + '\n');
    res.writeHead(200, { 'content-type': 'application/x-ndjson', 'content-length': String(line.length) });
    return res.end(line);
  }
  res.writeHead(200, { 'content-type': 'application/x-ndjson' });
  if (res.socket && res.socket.setNoDelay) res.socket.setNoDelay(true);
  await Promise.all(
    holes.map(async (id) => {
      const frame = await renderOne(mod, id, body);
      if (!res.destroyed) res.write(JSON.stringify(frame) + '\n');
    }),
  );
  res.end();
}

async function flushRevalidate(scope) {
  if (!scope.paths.length && !scope.tags.length) return;
  const host = process.env.KRATE_HOST_URL;
  const secret = process.env.KRATE_INTERNAL_SECRET;
  if (!host || !secret) return;
  const r = await fetch(host.replace(/\/$/, '') + '/__krate/internal/revalidate', {
    method: 'POST',
    headers: { 'content-type': 'application/json', 'x-krate-internal': secret },
    body: JSON.stringify({ paths: scope.paths, tags: scope.tags }),
  });
  const out = await r.json().catch(() => null);
  for (const s of (out && out.skipped) || []) console.warn(`[krate] revalidation skipped for ${s.target}: ${s.reason}`);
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

async function handleAPI(req, res) {
  const bundle = req.headers['x-krate-api-bundle'];
  const params = JSON.parse(req.headers['x-krate-api-params'] || '{}');
  const url = new URL(req.headers['x-krate-url'] || req.url, 'http://localhost');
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
  const ctx = {
    url: url.href,
    method,
    headers,
    cookies: parseCookies(req.headers.cookie),
    params,
    searchParams: Object.fromEntries(url.searchParams),
  };
  let response = await revalidateStore.run(scope, () => requestStore.run(ctx, () => fn(request, { params: thenable(params) })));
  await flushRevalidate(scope);
  if (!(response instanceof Response)) {
    response = response === undefined || response === null
      ? new Response(null, { status: 204 })
      : Response.json(response);
  }
  await sendResponse(res, response, method === 'HEAD');
  for (const task of scope.after) {
    Promise.resolve().then(task).catch((e) => console.error('[krate] after() task failed:', e));
  }
}

async function middlewareInfo(file) {
  const mod = await load(file);
  let matcher = mod.config && mod.config.matcher;
  if (typeof matcher === 'string') matcher = [matcher];
  if (!Array.isArray(matcher)) matcher = null;
  else matcher = matcher.map((m) => (typeof m === 'string' ? m : m && m.source)).filter(Boolean);
  return { matcher };
}

async function handleMiddleware(req, res) {
  const body = await readJSON(req);
  const mod = await load(body.bundle);
  const fn = typeof mod.middleware === 'function' ? mod.middleware : typeof mod.default === 'function' ? mod.default : null;
  if (!fn) return sendJSON(res, 200, { action: 'error', error: 'the middleware module exports no middleware function' });
  const request = new Request(body.url, { method: body.method || 'GET', headers: new Headers(body.headers || []) });
  request.nextUrl = new URL(body.url);
  request.cookies = {
    get: (name) => { const v = parseCookies(request.headers.get('cookie')).get(name); return v === undefined ? undefined : { name, value: v }; },
    has: (name) => parseCookies(request.headers.get('cookie')).has(name),
    getAll: () => [...parseCookies(request.headers.get('cookie'))].map(([name, value]) => ({ name, value })),
  };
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

async function handleInvalidate(req, res) {
  const body = await readJSON(req);
  const state = globalThis[Symbol.for('krate.cache.runtime')];
  let dataEntries = 0;
  if (state && typeof state.invalidate === 'function') {
    dataEntries = state.invalidate({ tags: body.tags || [] }).dataEntries || 0;
  }
  if (HOT && Array.isArray(body.bundles)) for (const b of body.bundles) modules.delete(b);
  sendJSON(res, 200, { dataEntries });
}

const server = http.createServer(async (req, res) => {
  try {
    if (!authorized(req)) {
      res.writeHead(403, { 'content-type': 'text/plain; charset=utf-8' });
      return res.end('forbidden');
    }
    const path = req.url.split('?')[0];
    if (path === '/render' && req.method === 'POST') return await handleRender(req, res);
    if (path === '/api') return await handleAPI(req, res);
    if (path === '/middleware' && req.method === 'POST') return await handleMiddleware(req, res);
    if (path === '/middleware-info' && req.method === 'POST') {
      const body = await readJSON(req);
      return sendJSON(res, 200, await middlewareInfo(body.bundle));
    }
    if (path === '/invalidate' && req.method === 'POST') return await handleInvalidate(req, res);
    sendJSON(res, 404, { error: 'not found' });
  } catch (e) {
    console.error('[krate] sidecar error:', e);
    if (res.headersSent) return res.destroy(e);
    sendJSON(res, 500, { error: 'Internal Server Error' });
  }
});
server.keepAliveTimeout = 60_000;
server.listen(0, '127.0.0.1', () => {
  process.stdout.write(READY + JSON.stringify({ port: server.address().port }) + '\n');
});
process.on('SIGTERM', () => {
  server.close(() => process.exit(0));
  setTimeout(() => process.exit(0), 2000).unref();
});
