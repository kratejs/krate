package build

// actionSidecarJS is the server-action endpoint shared by the Node (node:http,
// also used for Deno) and Bun sidecars. It works on web Request/Response
// objects; each sidecar adapts its own request type. It expects path, fs,
// pathToFileURL, ACTION_DIR and HOT to be defined by the host script.
//
// Wire format (see guides/server-actions.md):
//
//	request   application/json  {"args":[...]}
//	          multipart/urlencoded form fields; "__krate_args" (field, or query
//	          string for no-JS posts) holds a JSON array of leading arguments
//	          and the FormData is passed last
//	response  fetch mode (x-krate-action: fetch):
//	            200 {"ok":true,"result":R,"redirect":"/path"?}
//	            4xx/5xx {"ok":false,"error":{"message":M,"digest":D?}}
//	          native form post: 303 to the action's redirect, the sanitized
//	          X-Krate-Return path, or "/"; a returned state without a
//	          redirect is carried in a sealed, HttpOnly krate_flash cookie (60 s)
//
// Actions run inside an AsyncLocalStorage scope published on
// globalThis[Symbol.for('krate.action.store')]; @krate/runtime/server reads it
// for headers(), cookies() and getActionContext().
//
// Actions and API routes also run inside a revalidation scope
// (globalThis[Symbol.for('krate.revalidate.store')]): revalidatePath and
// revalidateTag from @krate/runtime/cache queue on it, and the sidecar sends
// the queue to the Krate host (KRATE_HOST_URL, authenticated with
// KRATE_INTERNAL_SECRET) and waits for it to be applied before it responds.
// A fetch-mode action response then carries "revalidated":true and
// "revalidation":{paths,tags}. It expects timingSafeEqual and createHmac to be imported.
const actionSidecarJS = `
const actionModuleCache = new Map();
let actionManifest = null;
let actionManifestTime = 0;
const ACTION_STORE = new AsyncLocalStorage();
globalThis[Symbol.for('krate.action.store')] = ACTION_STORE;
const REVALIDATE_STORE = new AsyncLocalStorage();
globalThis[Symbol.for('krate.revalidate.store')] = REVALIDATE_STORE;
const KRATE_HOST_URL = process.env.KRATE_HOST_URL || '';
const KRATE_INTERNAL_SECRET = process.env.KRATE_INTERNAL_SECRET || '';
const ACTION_MAX_BODY = Math.max(1, parseInt(process.env.KRATE_ACTION_MAX_BODY || '', 10) || (1 << 20));

// The data-cache runtime (Next-style fetch caching, shared cache state) staged
// by the host. Without it fetch cache options would be silently ignored, so a
// load failure is reported.
if (process.env.KRATE_CACHE_RUNTIME) {
  try {
    await import(pathToFileURL(process.env.KRATE_CACHE_RUNTIME).href);
  } catch (e) {
    console.error('[krate] data cache runtime failed to load; fetch cache options are not applied:', e);
  }
}

function newRevalidateScope(kind) {
  return { kind, paths: [], tags: [] };
}

// krateRunAfter runs the tasks an API route registered with after(), in order,
// once its response has been sent. A failing task is logged and does not stop
// the next one; revalidations they queue are applied at the end.
async function krateRunAfter(scope) {
  if (!scope || !scope.after || scope.after.length === 0) return;
  await REVALIDATE_STORE.run(scope, async () => {
    for (let task; (task = scope.after.shift()); ) {
      try { await task(); } catch (e) { console.error('[krate] after() task failed: ' + ((e && e.stack) || e)); }
    }
  });
  try { await flushRevalidate(scope); } catch (e) { console.error('[krate] revalidation after() failed: ' + ((e && e.message) || e)); }
}

// flushRevalidate applies a request's queued revalidations on the host and
// resolves with {paths, tags} (null when nothing was queued). It throws when
// the host cannot be reached or refuses, so the request fails loudly.
async function flushRevalidate(scope) {
  if (!scope || (scope.paths.length === 0 && scope.tags.length === 0)) return null;
  const payload = { paths: scope.paths.slice(), tags: Array.from(new Set(scope.tags)) };
  scope.paths.length = 0;
  scope.tags.length = 0;
  if (!KRATE_HOST_URL || !KRATE_INTERNAL_SECRET) {
    throw new Error('revalidatePath()/revalidateTag() need the Krate server: KRATE_HOST_URL is not set');
  }
  const res = await fetch(KRATE_HOST_URL + '/__krate/internal/revalidate', {
    method: 'POST',
    headers: { 'content-type': 'application/json', 'x-krate-internal': KRATE_INTERNAL_SECRET },
    body: JSON.stringify(payload),
  });
  const text = await res.text();
  if (!res.ok) throw new Error('revalidation failed: host answered ' + res.status + ' ' + text);
  let out = {};
  try { out = JSON.parse(text); } catch {}
  for (const s of out.skipped || []) console.warn('[krate] revalidation skipped for ' + s.target + ': ' + s.reason);
  return payload;
}

function internalAuthorized(value) {
  if (!KRATE_INTERNAL_SECRET || typeof value !== 'string') return false;
  const a = Buffer.from(value);
  const b = Buffer.from(KRATE_INTERNAL_SECRET);
  return a.length === b.length && timingSafeEqual(a, b);
}

// sidecarAuthorized gates every request to the sidecar on the host's secret.
// With no secret configured (the script run on its own) it lets requests in.
function sidecarAuthorized(value) {
  if (!KRATE_INTERNAL_SECRET) return true;
  return internalAuthorized(value);
}

// applyInternalLocal applies a host operation to this process's caches.
async function applyInternalLocal(op, payload) {
  if (op === 'cache-invalidate') {
    const rt = globalThis[Symbol.for('krate.cache.runtime')];
    const tags = Array.isArray(payload && payload.tags) ? payload.tags.filter((t) => typeof t === 'string') : [];
    if (rt && typeof rt.invalidate === 'function') {
      const out = rt.invalidate({ tags });
      // With a shared cache adapter the entries live outside this process too.
      if (tags.length && typeof rt.invalidateShared === 'function') out.dataEntries += await rt.invalidateShared(tags);
      return out;
    }
    return { dataEntries: 0 };
  }
  return { error: 'unknown internal op ' + op };
}

// broadcastInternal applies an operation on every worker; the Node script
// replaces it with a cluster fan-out when clustered.
let broadcastInternal = async (op, payload) => [await applyInternalLocal(op, payload)];

async function internalCacheInvalidate(headerValue, bodyText) {
  if (!internalAuthorized(headerValue)) return { status: 403, body: { error: 'forbidden' } };
  let payload = {};
  try { payload = JSON.parse(bodyText || '{}'); } catch { return { status: 400, body: { error: 'invalid body' } }; }
  const results = await broadcastInternal('cache-invalidate', payload);
  const failed = results.filter((r) => r && r.error);
  if (failed.length) return { status: 500, body: { error: failed.map((r) => r.error).join('; ') } };
  return { status: 200, body: { ok: true, workers: results.length, dataEntries: results.reduce((n, r) => n + ((r && r.dataEntries) || 0), 0) } };
}

function loadActionManifest() {
  const manifestPath = path.join(ACTION_DIR, 'manifest.json');
  try {
    const st = fs.statSync(manifestPath);
    if (!actionManifest || st.mtimeMs !== actionManifestTime) {
      actionManifest = JSON.parse(fs.readFileSync(manifestPath, 'utf8'));
      actionManifestTime = st.mtimeMs;
    }
  } catch {
    actionManifest = { actions: [] };
  }
  return actionManifest;
}

// krateHTTPFallback maps the signal thrown by notFound(), forbidden() and
// unauthorized() to its status (0 for any other error).
function krateHTTPFallback(err) {
  if (!err || typeof err !== 'object') return 0;
  const d = err.digest;
  if (d === 'NEXT_NOT_FOUND' || d === 'NEXT_HTTP_ERROR_FALLBACK;404' || err.__krateNotFound === true) return 404;
  if (d === 'NEXT_HTTP_ERROR_FALLBACK;403' || err.__krateHTTPStatus === 403) return 403;
  if (d === 'NEXT_HTTP_ERROR_FALLBACK;401' || err.__krateHTTPStatus === 401) return 401;
  return 0;
}
const KRATE_FALLBACK_LABEL = { 401: 'Unauthorized', 403: 'Forbidden', 404: 'Not Found' };

function actionHeaders(type, cookies) {
  const headers = new Headers({ 'content-type': type, 'cache-control': 'no-store' });
  for (const c of cookies || []) headers.append('set-cookie', c);
  return headers;
}

function actionJSON(body, status, cookies) {
  return new Response(JSON.stringify(body), { status, headers: actionHeaders('application/json', cookies) });
}

function actionFail(status, message, digest, cookies) {
  const error = { message };
  if (digest) error.digest = digest;
  return actionJSON({ ok: false, error }, status, cookies);
}

function safeActionRedirect(value) {
  if (typeof value !== 'string') return '';
  const to = value.trim();
  if (!to || to.charAt(0) !== '/' || to.charAt(1) === '/' || to.indexOf('\\') !== -1) return '';
  if (/[\u0000-\u001f\u007f]/.test(to)) return '';
  return to;
}

// safeExternalRedirect keeps an absolute http(s) URL from a redirect() signal
// that marked itself external (the OAuth redirect of @krate/auth signIn()).
// A redirect returned in an action's result is never external.
function safeExternalRedirect(value) {
  if (typeof value !== 'string' || /[\u0000-\u001f\u007f\\]/.test(value)) return '';
  try {
    const u = new URL(value.trim());
    return u.protocol === 'https:' || u.protocol === 'http:' ? u.href : '';
  } catch { return ''; }
}

// actionRedirectTarget takes what Next's redirect() takes: a path or an
// absolute URL. A URL on the request's host becomes its path; another origin
// is followed with a full navigation, but only when redirect() itself named
// it (thrown), never from an action's returned value.
function actionRedirectTarget(value, host, thrown) {
  const none = { to: '', external: false };
  if (typeof value !== 'string') return none;
  const v = value.trim();
  if (!/^https?:\/\//i.test(v)) return { to: safeActionRedirect(v), external: false };
  let u;
  try { u = new URL(v); } catch { return none; }
  const own = String(host || '').split(',')[0].trim().toLowerCase();
  if (own && u.host.toLowerCase() === own) return { to: safeActionRedirect(u.pathname + u.search + u.hash), external: false };
  return thrown ? { to: safeExternalRedirect(v), external: true } : none;
}

function parseActionCookies(header) {
  const jar = new Map();
  for (const part of String(header || '').split(';')) {
    const i = part.indexOf('=');
    if (i <= 0) continue;
    const name = part.slice(0, i).trim();
    if (!name || jar.has(name)) continue;
    let value = part.slice(i + 1).trim();
    if (value.startsWith('"') && value.endsWith('"')) value = value.slice(1, -1);
    try { value = decodeURIComponent(value); } catch {}
    jar.set(name, value);
  }
  return jar;
}

const COOKIE_NAME = /^[!#$%&'*+\-.^_\x60|~0-9A-Za-z]+$/;

function serializeActionCookie(name, value, opts) {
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
  // Browsers drop SameSite=None cookies that are not Secure.
  if (o.secure || sameText.toLowerCase() === 'none') s += '; Secure';
  if (sameText) s += '; SameSite=' + sameText;
  return s;
}

// requestIsHTTPS: the host sets X-Forwarded-Proto from what it observed (or from
// the trusted proxy), so it is the scheme the client used.
function requestIsHTTPS(headers) {
  return String(headers.get('x-forwarded-proto') || '').split(',')[0].trim().toLowerCase() === 'https';
}

// sealFlash seals the flash JSON for the krate_flash cookie: AES-256-GCM under
// SHA-256("krate-flash-seal\0" + key), "f1." + base64url(iv + ciphertext + tag),
// "krate-flash" as associated data (the Go host and the portable handler open
// the same format). A forged or foreign cookie does not open, and the state is
// not readable from the cookie. The key is KRATE_FLASH_SECRET when set (servers
// behind a load balancer share it), else the per-process internal secret.
// Without either (the script run on its own) the value is plain base64url.
const KRATE_FLASH_KEY = process.env.KRATE_FLASH_SECRET || KRATE_INTERNAL_SECRET;
async function sealFlash(json) {
  if (!KRATE_FLASH_KEY) return Buffer.from(json).toString('base64url');
  if (!nodeCrypto) nodeCrypto = await import('node:crypto');
  const key = nodeCrypto.createHash('sha256').update('krate-flash-seal\0' + KRATE_FLASH_KEY).digest();
  const iv = nodeCrypto.randomBytes(12);
  const cipher = nodeCrypto.createCipheriv('aes-256-gcm', key, iv);
  cipher.setAAD(Buffer.from('krate-flash'));
  const body = Buffer.concat([cipher.update(json, 'utf8'), cipher.final()]);
  return 'f1.' + Buffer.concat([iv, body, cipher.getAuthTag()]).toString('base64url');
}

function makeActionContext(req, id, urlPath) {
  const jar = parseActionCookies(req.headers.get('cookie'));
  const setCookies = [];
  const https = requestIsHTTPS(req.headers);
  // Cookies set over https are Secure unless the action says otherwise.
  const withSecure = (opts) => Object.assign({}, opts, { secure: opts && opts.secure !== undefined ? opts.secure : https });
  const cookies = {
    get(name) { return jar.get(name); },
    getAll() { return Array.from(jar, ([name, value]) => ({ name, value })); },
    has(name) { return jar.has(name); },
    set(name, value, opts) { setCookies.push(serializeActionCookie(name, value, withSecure(opts))); jar.set(name, String(value)); },
    delete(name, opts) { setCookies.push(serializeActionCookie(name, '', withSecure(Object.assign({}, opts, { maxAge: 0 })))); jar.delete(name); },
  };
  return { actionId: id, url: urlPath, method: 'POST', headers: req.headers, cookies, setCookies };
}

let inlineTokenKey = null;
let nodeCrypto = null;

// openInlineToken verifies and decrypts the closure token of an inline action
// (AES-256-GCM, authenticated against the action id, see inline_actions.go).
async function openInlineToken(token, entry) {
  const values = await openSealedToken(token, entry);
  if (values.length !== entry.captures.length) throw new Error('closure token does not match the action');
  return values;
}

// openSealedToken verifies and decrypts a "k1." token for the action: the
// closed-over values of an inline action, or the arguments a module action was
// bound to when it crossed into a client component.
async function openSealedToken(token, entry) {
  if (typeof token !== 'string' || !token.startsWith('k1.')) throw new Error('missing closure token');
  if (!nodeCrypto) nodeCrypto = await import('node:crypto');
  if (!inlineTokenKey) {
    const secret = process.env.KRATE_ACTION_SECRET || loadActionManifest().key || '';
    if (!secret) throw new Error('no action encryption key');
    inlineTokenKey = nodeCrypto.createHash('sha256').update('krate-inline-action\0' + secret).digest();
  }
  const buf = Buffer.from(token.slice(3), 'base64url');
  if (buf.length < 12 + 16) throw new Error('truncated closure token');
  const decipher = nodeCrypto.createDecipheriv('aes-256-gcm', inlineTokenKey, buf.subarray(0, 12));
  decipher.setAAD(Buffer.from(entry.id));
  decipher.setAuthTag(buf.subarray(buf.length - 16));
  const text = Buffer.concat([decipher.update(buf.subarray(12, buf.length - 16)), decipher.final()]).toString('utf8');
  const values = JSON.parse(text);
  if (!Array.isArray(values)) throw new Error('closure token does not match the action');
  return values.map(decodeInlineValue);
}

function decodeInlineValue(v) {
  if (Array.isArray(v)) return v.map(decodeInlineValue);
  if (v && typeof v === 'object') {
    if (typeof v.$ === 'string') {
      if (v.$ === 'u') return undefined;
      if (v.$ === 'n') return BigInt(v.v);
      if (v.$ === 'd') return new Date(v.v);
      if (v.$ === 'o') {
        const wrapped = {};
        for (const k of Object.keys(v.v)) wrapped[k] = decodeInlineValue(v.v[k]);
        return wrapped;
      }
    }
    const out = {};
    for (const k of Object.keys(v)) out[k] = decodeInlineValue(v[k]);
    return out;
  }
  return v;
}

function describeActionValue(v) {
  if (v === null) return 'null';
  if (Array.isArray(v)) return 'an array';
  return typeof v === 'undefined' ? 'undefined' : 'a ' + typeof v;
}

// checkActionExports runs once when an action module loads: an export built by
// a wrapper (export const save = createAction(...)) can only be judged then.
// Every non-function export is reported with its name; calls to it fail, the
// module's other actions keep working.
function checkActionExports(mod, loaded) {
  for (const a of (loadActionManifest().actions || [])) {
    if (a.file !== loaded.file) continue;
    const value = a.export === 'default' ? (mod.default || mod[a.export]) : mod[a.export];
    if (typeof value !== 'function') {
      console.error('[krate] ' + (a.source || a.file) + ': export "' + a.export + '" is not a function (got ' + describeActionValue(value) + '). Every export of a "use server" module must be a function; a wrapper such as createAction(...) must return one.');
    }
  }
}

function leadingActionArgs(raw) {
  if (raw == null || raw === '') return [];
  try {
    const v = JSON.parse(String(raw));
    return Array.isArray(v) ? v : [];
  } catch {
    return null;
  }
}

async function krateRunAction(req, urlPath, search) {
  const site = String(req.headers.get('sec-fetch-site') || '').toLowerCase();
  if (site === 'cross-site') return actionFail(403, 'cross-site server action rejected');
  const origin = req.headers.get('origin');
  const host = req.headers.get('x-forwarded-host') || req.headers.get('host');
  if (origin && host) {
    try {
      if (new URL(origin).host !== host) return actionFail(403, 'cross-origin server action rejected');
    } catch {
      return actionFail(403, 'invalid action origin');
    }
  }
  const declared = Number(req.headers.get('content-length') || 0);
  if (declared > ACTION_MAX_BODY) return actionFail(413, 'server action request body too large');
  let id = '';
  try { id = decodeURIComponent(urlPath.slice('/__krate/action/'.length)); } catch {}
  const entry = (loadActionManifest().actions || []).find((a) => a.id === id);
  if (!entry) return actionFail(404, 'Server action not found');
  const file = path.join(ACTION_DIR, entry.file || '');
  if (!file.startsWith(ACTION_DIR + path.sep)) return actionFail(404, 'Server action not found');
  let mod = actionModuleCache.get(file);
  if (!mod || HOT) {
    mod = await import(pathToFileURL(file).href + (HOT ? '?t=' + Date.now() : ''));
    checkActionExports(mod, entry);
    if (!HOT) actionModuleCache.set(file, mod);
  }
  const fn = entry.export === 'default' ? (mod.default || mod[entry.export]) : mod[entry.export];
  if (typeof fn !== 'function') {
    const what = 'Server action export "' + entry.export + '" of ' + (entry.source || entry.file) + ' is not a function (got ' + describeActionValue(mod[entry.export]) + ')';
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
      args = leadingActionArgs(raw);
      if (args === null) throw new Error('bad __krate_args');
      args.push(fd);
    }
  } catch {
    return actionFail(400, 'Invalid server action request body');
  }

  if (entry.inline && entry.captures && entry.captures.length > 0) {
    // A hoisted inline action: its closed-over values arrive sealed in a token
    // (the first leading argument, or the URL query for JSON calls).
    let token = typeof args[0] === 'string' && args[0].startsWith('k1.') ? args.shift() : null;
    if (!token) {
      const q = leadingActionArgs(query.get('__krate_args'));
      if (q && typeof q[0] === 'string' && q[0].startsWith('k1.')) token = q[0];
    }
    let captured = null;
    try {
      captured = await openInlineToken(token, entry);
    } catch (e) {
      console.error('[krate] rejected closure data for server action ' + (entry.source || id) + ': ' + ((e && e.message) || e));
      return actionFail(400, 'Invalid server action request');
    }
    args.unshift(...captured);
  }

  // Arguments a module action was bound to before it was passed to a client
  // component arrive sealed in the URL, never in the body, so a client cannot
  // choose them. A token for another action, or a forged one, fails.
  const boundToken = query.get('__krate_bound');
  if (boundToken !== null) {
    try {
      if (entry.inline) throw new Error('an inline action has no bound arguments');
      args.unshift(...(await openSealedToken(boundToken, entry)));
    } catch (e) {
      console.error('[krate] rejected bound arguments for server action ' + (entry.source || id) + ': ' + ((e && e.message) || e));
      return actionFail(400, 'Invalid server action request');
    }
  }

  const ctx = makeActionContext(req, id, urlPath);
  const revalidateScope = newRevalidateScope('action');
  let result;
  let redirect = '';
  let external = false;
  let thrown = false;
  let failure = null;
  let fallback = 0;
  try {
    result = await REVALIDATE_STORE.run(revalidateScope, () => ACTION_STORE.run(ctx, () => fn(...args)));
  } catch (e) {
    if (e && typeof e.__krateRedirect === 'string') { redirect = e.__krateRedirect; external = e.__krateRedirectExternal === true; thrown = true; }
    else if ((fallback = krateHTTPFallback(e))) failure = null;
    else failure = e === undefined ? new Error('undefined') : e;
  }
  // Revalidations are applied before the response (also when the action
  // failed after calling them): the next render reads the new data.
  let revalidation = null;
  try {
    revalidation = await flushRevalidate(revalidateScope);
  } catch (e) {
    if (!failure) failure = e;
  }
  if (!redirect && result && typeof result === 'object' && typeof result.redirect === 'string') redirect = result.redirect;
  if (external) redirect = safeExternalRedirect(redirect);
  else ({ to: redirect, external } = actionRedirectTarget(redirect, req.headers.get('x-forwarded-host') || req.headers.get('host'), thrown));
  if (fallback && !failure) {
    // notFound(), forbidden() or unauthorized() in an action: JSON for the fetch
    // client; a native form post gets the status and the host swaps in the
    // nearest segment page (X-Krate-Fallback).
    const label = KRATE_FALLBACK_LABEL[fallback];
    if (fetchMode) return actionFail(fallback, label, undefined, ctx.setCookies);
    const fh = actionHeaders('text/plain; charset=utf-8', ctx.setCookies);
    fh.set('x-krate-fallback', String(fallback));
    return new Response(fallback + ' ' + label + '\n', { status: fallback, headers: fh });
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
    console.error('[krate] server action ' + entry.export + ' (' + (entry.source || id) + ') failed, digest ' + digest + ':', failure);
    const message = HOT ? String((failure && failure.message) || failure) : 'Server action failed';
    if (fetchMode) return actionFail(500, message, digest, ctx.setCookies);
    return new Response('Server action failed (digest ' + digest + ')\n', { status: 500, headers: actionHeaders('text/plain; charset=utf-8', ctx.setCookies) });
  }
  if (fetchMode) return new Response(body, { status: 200, headers: actionHeaders('application/json', ctx.setCookies) });
  const headers = actionHeaders('text/plain; charset=utf-8', ctx.setCookies);
  headers.set('location', redirect || req.headers.get('x-krate-return') || '/');
  // The returned state (validation errors, "saved") would be lost across the
  // 303. Carry it in a short-lived cookie that the next page's useActionState
  // reads for this action (see __krateActionState).
  if (!redirect && result !== undefined) {
    try {
      const json = JSON.stringify({ a: id, r: result });
      if (Buffer.byteLength(json) * 4 / 3 <= 3000) headers.append('set-cookie', 'krate_flash=' + (await sealFlash(json)) + '; Path=/; Max-Age=60; HttpOnly; SameSite=Lax' + (requestIsHTTPS(req.headers) ? '; Secure' : ''));
      else console.warn('[krate] action ' + entry.export + ' returned state too large to carry across the redirect; it is not shown after a no-JS submit');
    } catch {}
  }
  return new Response(null, { status: 303, headers });
}
`

// actionSidecarNodeAdapter turns a node:http request into a web Request for
// krateRunAction and writes the Response back.
const actionSidecarNodeAdapter = `
async function sendActionResponse(res, response) {
  res.statusCode = response.status;
  response.headers.forEach((value, key) => { if (key !== 'set-cookie') res.setHeader(key, value); });
  const cookies = typeof response.headers.getSetCookie === 'function' ? response.headers.getSetCookie() : [];
  if (cookies.length) res.setHeader('set-cookie', cookies);
  res.end(Buffer.from(await response.arrayBuffer()));
}

async function runAction(req, res, urlObj) {
  const chunks = [];
  let total = 0;
  for await (const chunk of req) {
    total += chunk.length;
    if (total > ACTION_MAX_BODY) {
      return sendActionResponse(res, actionFail(413, 'server action request body too large'));
    }
    chunks.push(chunk);
  }
  const headers = new Headers();
  for (const [k, v] of Object.entries(req.headers)) {
    if (v !== undefined) headers.set(k, Array.isArray(v) ? v.join(k === 'cookie' ? '; ' : ', ') : v);
  }
  const request = new Request('http://localhost' + urlObj.pathname + urlObj.search, { method: 'POST', headers, body: Buffer.concat(chunks) });
  return sendActionResponse(res, await krateRunAction(request, urlObj.pathname, urlObj.search));
}
`

// apiSidecarClusterJS fans host operations out to every clustered Node API
// worker through the primary, like the SSR renderer: the worker that received
// the request answers once all live workers acknowledged.
const apiSidecarClusterJS = `
if (WORKERS > 1 && cluster.isPrimary) {
  // Node leaves scheduling to the OS on Windows (SCHED_NONE), where one
  // worker tends to accept every connection. Round-robin keeps clustered
  // caches - and therefore revalidation fan-out - reachable on every platform.
  cluster.schedulingPolicy = cluster.SCHED_RR;
  const broadcasts = new Map();
  const finish = (id) => {
    const b = broadcasts.get(id);
    if (!b || b.remaining.size > 0) return;
    broadcasts.delete(id);
    if (b.origin.isConnected()) b.origin.send({ type: 'krate:bcast-done', id, results: b.results });
  };
  cluster.on('message', (worker, msg) => {
    if (!msg || typeof msg !== 'object') return;
    if (msg.type === 'krate:bcast') {
      const live = Object.values(cluster.workers || {}).filter((w) => w && w.isConnected());
      broadcasts.set(msg.id, { origin: worker, remaining: new Set(live.map((w) => w.id)), results: [] });
      for (const w of live) w.send({ type: 'krate:apply', id: msg.id, op: msg.op, payload: msg.payload });
      finish(msg.id);
    } else if (msg.type === 'krate:applied') {
      const b = broadcasts.get(msg.id);
      if (!b) return;
      b.results.push(msg.result);
      b.remaining.delete(worker.id);
      finish(msg.id);
    }
  });
  cluster.on('exit', (worker) => {
    for (const [id, b] of broadcasts) if (b.remaining.delete(worker.id)) finish(id);
  });
} else if (cluster.isWorker) {
  let seq = 0;
  const waiters = new Map();
  process.on('message', (msg) => {
    if (!msg || typeof msg !== 'object') return;
    if (msg.type === 'krate:apply') {
      Promise.resolve()
        .then(() => applyInternalLocal(msg.op, msg.payload || {}))
        .catch((e) => ({ error: String((e && e.message) || e) }))
        .then((result) => process.send({ type: 'krate:applied', id: msg.id, result }));
    } else if (msg.type === 'krate:bcast-done') {
      const done = waiters.get(msg.id);
      if (done) { waiters.delete(msg.id); done(Array.isArray(msg.results) ? msg.results : []); }
    }
  });
  broadcastInternal = (op, payload) => new Promise((resolve) => {
    const id = process.pid + '-' + (++seq);
    waiters.set(id, resolve);
    process.send({ type: 'krate:bcast', id, op, payload });
  });
}
`
