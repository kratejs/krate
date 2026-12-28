// The Krate server's JavaScript sidecar (Node, Bun or Deno). The Rust host
// starts it, reads the port it listens on from its first stdout line and
// sends it renders of request-time pages, API requests and middleware
// calls. Every request must carry the per-process secret. It exits when the
// host closes its stdin (the host died or stopped it). What it does with a
// request is in core.mjs, which it shares with the engines in the server.

import http from 'node:http';
import process from 'node:process';
import { Readable } from 'node:stream';
import { pathToFileURL } from 'node:url';
import { timingSafeEqual } from 'node:crypto';
import path from 'node:path';
import fs from 'node:fs';
import cluster from 'node:cluster';
import { createCore, headerText } from './core.mjs';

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

function authorized(req) {
  const got = req.headers['x-krate-sidecar'];
  if (typeof got !== 'string' || SECRET.length === 0) return false;
  const b = Buffer.from(got, 'utf8');
  return b.length === SECRET.length && timingSafeEqual(b, SECRET);
}

const HOST_AGENT = new http.Agent({ keepAlive: true, maxSockets: 32 });
function post(url, body, headers, timeout) {
  return new Promise((ok, fail) => {
    const data = Buffer.from(body);
    const req = http.request(url, {
      method: 'POST',
      agent: HOST_AGENT,
      timeout,
      headers: { ...headers, 'content-length': data.length },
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

const actionManifests = new Map();

function actionManifest(dir) {
  const file = path.join(dir, 'manifest.json');
  let st;
  try { st = fs.statSync(file); } catch { return null; }
  const hit = actionManifests.get(dir);
  if (hit && hit.mtime === st.mtimeMs) return hit.manifest;
  let manifest = { actions: [] };
  try { manifest = JSON.parse(fs.readFileSync(file, 'utf8')); } catch {}
  actionManifests.set(dir, { mtime: st.mtimeMs, manifest });
  return manifest;
}

const core = createCore({
  hot: HOT,
  secret: SECRET,
  load,
  forget: (file) => modules.delete(file),
  manifest: actionManifest,
  actionFile(dir, name) {
    const file = path.join(dir, name);
    return file.startsWith(dir + path.sep) ? file : null;
  },
  post,
});

async function handleRender(req, res) {
  const body = await readJSON(req);
  const type = { 'content-type': 'application/x-ndjson' };
  const line = (frame) => JSON.stringify(frame) + '\n';
  await core.render(body, {
    // One hole: one write with its length.
    only(frame) {
      const data = Buffer.from(line(frame));
      res.writeHead(200, { ...type, 'content-length': String(data.length) });
      res.write(data);
    },
    open() {
      res.writeHead(200, type);
      if (res.socket && res.socket.setNoDelay) res.socket.setNoDelay(true);
    },
    frame(frame) { if (!res.destroyed) res.write(line(frame)); },
  });
  res.end();
}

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

async function handleAPI(req, res) {
  const own = ['x-krate-sidecar', 'x-krate-api-bundle', 'x-krate-api-params', 'x-krate-url'];
  const [bundle, params, url] = own.slice(1).map((k) => headerText(req.headers[k]));
  for (const k of own) delete req.headers[k];
  const headers = new Headers();
  for (const [k, v] of Object.entries(req.headers)) {
    if (Array.isArray(v)) for (const x of v) headers.append(k, x);
    else if (v !== undefined) headers.append(k, v);
  }
  const ac = new AbortController();
  res.on('close', () => { if (!res.writableEnded) ac.abort(); });
  const method = req.method.toUpperCase();
  const answer = await core.api({
    bundle,
    params: JSON.parse(params || '{}'),
    url: url || req.url,
    method,
    headers,
    get body() { return method !== 'GET' && method !== 'HEAD' ? Readable.toWeb(req) : undefined; },
    signal: ac.signal,
    node: () => ({ req, res }),
  });
  if (!answer) return;
  await sendResponse(res, answer.response, method === 'HEAD');
  if (answer.after) answer.after();
}

// Clustered, an invalidation reaches every worker through the primary.
let bcastSeq = 0;
const bcastWaiters = new Map();
if (CLUSTERED && cluster.isWorker) {
  process.on('message', (msg) => {
    if (!msg || typeof msg !== 'object') return;
    if (msg.type === 'krate:apply') {
      let result;
      try { result = core.invalidate(msg.payload || {}); } catch (e) { result = { error: String((e && e.message) || e) }; }
      process.send({ type: 'krate:applied', id: msg.id, result });
    } else if (msg.type === 'krate:bcast-done') {
      const done = bcastWaiters.get(msg.id);
      if (done) { bcastWaiters.delete(msg.id); done(msg.results || []); }
    }
  });
}

async function handleInvalidate(req, res) {
  const body = await readJSON(req);
  if (!(CLUSTERED && cluster.isWorker)) return sendJSON(res, 200, core.invalidate(body));
  const id = process.pid + '-' + ++bcastSeq;
  const results = await new Promise((ok) => {
    bcastWaiters.set(id, ok);
    process.send({ type: 'krate:bcast', id, payload: body });
  });
  const dataEntries = results.reduce((n, r) => n + ((r && r.dataEntries) || 0), 0);
  sendJSON(res, 200, { dataEntries, workers: results.length });
}

async function handleAction(req, res) {
  const dir = path.resolve(headerText(req.headers['x-krate-action-dir']));
  const urlPath = headerText(req.headers['x-krate-action-path']);
  const chunks = [];
  for await (const c of req) chunks.push(c);
  const headers = new Headers();
  for (const [k, v] of Object.entries(req.headers)) {
    if (v === undefined || k === 'x-krate-sidecar' || k === 'x-krate-action-dir' || k === 'x-krate-action-path' || k === 'x-krate-url') continue;
    headers.set(k, Array.isArray(v) ? v.join(k === 'cookie' ? '; ' : ', ') : v);
  }
  const at = { dir, path: urlPath, url: headerText(req.headers['x-krate-url']) };
  const response = await core.action(at, headers, Buffer.concat(chunks));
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
    if (route === '/middleware' && req.method === 'POST') return sendJSON(res, 200, await core.middleware(await readJSON(req)));
    if (route === '/middleware-info' && req.method === 'POST') {
      return sendJSON(res, 200, await core.middlewareInfo((await readJSON(req)).bundle));
    }
    if (route === '/auth-info' && req.method === 'POST') {
      return sendJSON(res, 200, await core.authInfo(await readJSON(req)));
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
