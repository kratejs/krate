// What the server's JavaScript does with a request, wherever it runs: renders
// of request-time pages, API routes, middleware and server actions, with
// their contexts, errors, redirects, metadata and caches. The sidecar
// (sidecar.mjs: Node, Bun or Deno) and the engines in the server's own process
// (embedded.mjs) both use it, so they answer alike.
//
// `host` says what differs:
//   hot               development: errors in full, modules load again
//   secret            what the server signs session headers with (bytes)
//   load(file)        imports a server bundle
//   forget(file)      drops it, so that it loads again
//   manifest(dir)     the manifest of the server actions, the same object
//                     until the file changes
//   actionFile(dir, file)  the path of an action bundle, null outside of dir
//   post(url, body, headers, timeout)  asks the server for JSON

import { AsyncLocalStorage } from 'node:async_hooks';
import { timingSafeEqual, createHash, createHmac, createCipheriv, createDecipheriv, randomBytes } from 'node:crypto';

const METHODS = ['GET', 'HEAD', 'POST', 'PUT', 'PATCH', 'DELETE', 'OPTIONS'];

// The server percent-encodes paths and params: headers carry ASCII only.
export const headerText = (v) => decodeURIComponent(String(v || ''));

export function createCore(host) {
const HOT = host.hot;
const SECRET = host.secret;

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

// What the server offers @krate/auth (packages/auth/src/host.ts). The
// package trusts the internal x-krate-auth-* headers only when this is here:
// every request then came through the server, which removes a client's own.
function askHost(route, body, timeout) {
  const url = process.env.KRATE_HOST_URL;
  const secret = process.env.KRATE_INTERNAL_SECRET;
  if (!url || !secret) return Promise.reject(new Error('KRATE_HOST_URL is not set'));
  return host.post(new URL(route, url), JSON.stringify(body), { 'content-type': 'application/json', 'x-krate-internal': secret }, timeout);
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

// The query of a request. A render that looks at it is of this request alone,
// so it is not cached (the same as for cookies() and headers()).
function trackedQuery(rec, scope) {
  const read = (k) => { if (typeof k === 'string' && (k !== 'then' || Object.hasOwn(rec, k))) scope.noStore = true; };
  const view = (target) => new Proxy(target, {
    get(t, k) { read(k); return Reflect.get(t, k); },
    has(t, k) { read(k); return Reflect.has(t, k); },
    ownKeys(t) { scope.noStore = true; return Reflect.ownKeys(t); },
    getOwnPropertyDescriptor(t, k) { read(k); return Reflect.getOwnPropertyDescriptor(t, k); },
  });
  const plain = view({ ...rec });
  return {
    plain,
    prop: view(Object.defineProperty({ ...rec }, 'then', { enumerable: false, value: (ok) => ok(plain) })),
  };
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
async function pageMetadata(mod, ctx, searchParams, body) {
  const segs = Array.isArray(mod.__krateMetadata) ? mod.__krateMetadata : [];
  if (!segs.some((m) => m && (m.metadata || typeof m.generateMetadata === 'function'))) return '';
  if (typeof mod.__krateResolveMetadata !== 'function') return '';
  const r = await mod.__krateResolveMetadata(
    segs.map((m) => ({ mod: m, file: body.route || '' })),
    { params: ctx.params, searchParams },
  );
  for (const e of r.errors || []) console.error(`[krate] generateMetadata failed in ${e.file}:`, e.error);
  return mod.__krateRenderMetadataTags(r.metadata, r.templates, new URL(body.url).pathname);
}

// Whether and how long the host may keep what a render made.
const caching = (scope) => ({
  tags: [...scope.tags],
  revalidate: scope.revalidate || 0,
  noStore: !!(scope.noStore || scope.errorCaught),
});

async function renderOne(mod, id, body, deferred) {
  const scope = { route: body.route || '', tags: new Set(), revalidate: 0, noStore: false };
  const ctx = requestContext(body);
  const query = trackedQuery(ctx.searchParams, scope);
  ctx.searchParams = query.plain;
  const props = { params: thenable(ctx.params), searchParams: query.prop };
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
            return mod.renderStream(props, { defer: (bid, work) => deferred.push({ id: bid, work, scope }) });
          }
          if (id === 'page') return mod.render(props);
          if (typeof mod.renderHole !== 'function') throw new Error('the server bundle has no hole ' + id);
          return mod.renderHole(id, props);
        }),
      ),
    );
    html = String(html ?? '');
    let head = scope.hints && scope.hints.size ? [...scope.hints].join('') : '';
    if (id === 'page') head = (await requestStore.run(ctx, () => renderStore.run(scope, () => pageMetadata(mod, ctx, query.prop, body)))) + head;
    if (head) html = '<!--krate-head-->' + head + '<!--/krate-head-->' + html;
    const frame = { id, html, ...caching(scope) };
    if (deferred && deferred.length) frame.defer = deferred.map((d) => d.id);
    return frame;
  } catch (e) {
    const c = classify(e);
    if (c.status === 500) console.error(`[krate] render error in ${body.route || '?'} (${id}, digest ${c.digest}):`, e && e.stack ? e.stack : e);
    return { id, ...c, noStore: true };
  }
}

// A streamed boundary's frame once its content settled. It says again how the
// page may be cached: the page frame went out before the boundary read its
// cookies or data.
async function boundaryFrame(d, route) {
  try {
    const html = String((await d.work) ?? '');
    return { id: d.id, html, ...caching(d.scope) };
  } catch (e) {
    const c = classify(e);
    if (c.status === 500) console.error(`[krate] render error in ${route || '?'} (${d.id}, digest ${c.digest}):`, e && e.stack ? e.stack : e);
    return { id: d.id, ...c, noStore: true };
  }
}

// Renders the holes of a page. `sink` gets each frame: `only` the one frame
// of a render without more to come, else `open` and then `frame` for each.
async function render(body, sink) {
  const mod = await host.load(body.bundle);
  const holes = body.holes || [];
  const deferred = [];
  if (holes.length === 1) {
    const frame = await renderOne(mod, holes[0], body, deferred);
    if (!deferred.length) return sink.only(frame);
    sink.open();
    sink.frame(frame);
  } else {
    sink.open();
    await Promise.all(
      holes.map(async (id) => sink.frame(await renderOne(mod, id, body, id === 'page' ? deferred : null))),
    );
  }
  // The page's streamed boundaries, in completion order.
  await Promise.all(deferred.map(async (d) => sink.frame(await boundaryFrame(d, body.route))));
}

// Applies a request's queued revalidations on the host and resolves with
// {paths, tags} (null when nothing was queued). Strict (actions): fails
// when the host cannot be reached or refuses.
async function flushRevalidate(scope, strict = false) {
  if (!scope.paths.length && !scope.tags.length) return null;
  const payload = { paths: scope.paths.slice(), tags: [...new Set(scope.tags)] };
  scope.paths.length = 0;
  scope.tags.length = 0;
  const server = process.env.KRATE_HOST_URL;
  const secret = process.env.KRATE_INTERNAL_SECRET;
  if (!server || !secret) {
    if (strict) throw new Error('revalidatePath()/revalidateTag() need the Krate server: KRATE_HOST_URL is not set');
    return null;
  }
  const r = await fetch(server.replace(/\/$/, '') + '/__krate/internal/revalidate', {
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

// Runs an API route. Resolves with the response and a function for what
// after() queued, to be called once the response is sent; null when a
// handler(req, res) of the Pages Router answered by itself. `input` has
// bundle, params, method, url, headers, body, signal, and node() for the
// request and response such a handler takes.
async function api(input) {
  const { params, method, headers } = input;
  const url = new URL(input.url, 'http://localhost');
  const mod = await host.load(input.bundle);
  const exported = METHODS.filter((m) => typeof mod[m] === 'function');
  let fn = mod[method];
  if (!fn && method === 'HEAD') fn = mod.GET;
  const legacy = !fn && typeof mod.default === 'function' ? mod.default : null;
  if (!fn && legacy && legacy.length <= 1) fn = legacy;
  if (!fn && !legacy) {
    const allow = [...new Set([...exported, ...(exported.includes('GET') ? ['HEAD'] : []), 'OPTIONS'])].join(', ');
    if (method === 'OPTIONS') {
      return { response: new Response(null, { status: 204, headers: { allow } }) };
    }
    return { response: Response.json({ error: 'Method Not Allowed' }, { status: 405, headers: { allow, 'cache-control': 'no-store' } }) };
  }
  const scope = { kind: 'api', paths: [], tags: [], after: [] };
  if (!fn) {
    const { req, res } = input.node();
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
    return null;
  }
  const content = input.body;
  const request = new Request(url.href, {
    method,
    headers,
    body: content,
    duplex: content ? 'half' : undefined,
    signal: input.signal,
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
  const after = () => {
    for (const task of scope.after) {
      Promise.resolve().then(task).catch((e) => console.error('[krate] after() task failed:', e));
    }
  };
  return { response, after };
}

function middlewareFunction(mod) {
  return typeof mod.middleware === 'function' ? mod.middleware : typeof mod.default === 'function' ? mod.default : null;
}

async function middlewareInfo(file) {
  const mod = await host.load(file);
  let matcher = mod.config && mod.config.matcher;
  if (typeof matcher === 'string') matcher = [matcher];
  if (!Array.isArray(matcher)) matcher = null;
  else matcher = matcher.map((m) => (typeof m === 'string' ? m : m && m.source)).filter(Boolean);
  return { matcher, auth: HOT ? null : await describeAuth(middlewareFunction(mod)) };
}

async function middleware(body) {
  const mod = await host.load(body.bundle);
  const fn = middlewareFunction(mod);
  if (!fn) return { action: 'error', error: 'the middleware module exports no middleware function' };
  const request = new Request(body.url, { method: body.method || 'GET', headers: new Headers(body.headers || []) });
  request.nextUrl = makeNextUrl(body.url);
  request.cookies = makeRequestCookies(request.headers.get('cookie'));
  let result;
  try {
    result = await fn(request, { waitUntil() {} });
  } catch (e) {
    console.error('[krate] middleware error:', e);
    return { action: 'error', error: (e && e.message) || String(e) };
  }
  if (!result) return { action: 'next', headers: [] };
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
  if (rewrite) return { action: 'rewrite', url: rewrite, headers, requestHeaders };
  if (next) return { action: 'next', headers, requestHeaders };
  const location = result.headers.get('location');
  if (result.status >= 300 && result.status < 400 && location) {
    return { action: 'redirect', status: result.status, location, headers };
  }
  const text = result.body ? Buffer.from(await result.arrayBuffer()).toString('base64') : '';
  return { action: 'respond', status: result.status, headers, body: text };
}

// Drops this process's cached data and, in development, modules.
function invalidate(body) {
  const state = globalThis[Symbol.for('krate.cache.runtime')];
  let dataEntries = 0;
  if (state && typeof state.invalidate === 'function') {
    dataEntries = state.invalidate({ tags: body.tags || [] }).dataEntries || 0;
  }
  if (HOT && Array.isArray(body.bundles)) for (const b of body.bundles) host.forget(b);
  return { dataEntries };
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
const actionsChecked = new Set();
let tokenKey = null;
let manifestSeen = null;

function actionManifest(dir) {
  const manifest = host.manifest(dir) || { actions: [] };
  if (manifest !== manifestSeen) tokenKey = null;
  manifestSeen = manifest;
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
  const file = host.actionFile(dir, entry.file || '');
  if (!file) return actionFail(404, 'Server action not found');
  const mod = await host.load(file);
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
  const asked = req.headers.get('x-forwarded-host') || req.headers.get('host');
  if (external) redirect = safeExternalRedirect(redirect);
  else ({ to: redirect, external } = actionRedirectTarget(redirect, asked, thrown));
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

// Runs a server action. `at` has the actions directory, the path of the
// endpoint and the URL.
function action(at, headers, body) {
  const url = new URL(at.url || at.path, 'http://localhost');
  const origin = headers.get('host') || 'localhost';
  const request = new Request('http://' + origin + url.pathname + url.search, { method: 'POST', headers, body });
  return runAction(request, at.dir, at.path, url.search);
}

async function authInfo(body) {
  const mod = await host.load(body.bundle);
  return { auth: await describeAuth(mod.POST || mod.GET) };
}

return { render, api, action, middleware, middlewareInfo, authInfo, invalidate };
}
