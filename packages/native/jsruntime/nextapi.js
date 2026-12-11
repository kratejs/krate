// Next.js Pages Router API helpers for default-export handler(req, res)
// routes, shared by the embedded runner and the Node/Bun sidecars so every
// runtime gives the same req.query, req.cookies, req.body and res.status/
// json/send/redirect. Plain ES5 with no backticks: it is embedded in Go raw
// strings.
(function () {
  'use strict';
  var G = globalThis;
  if (G.__krateNextAPI) return;

  function decode(s) {
    try { return decodeURIComponent(s.replace(/\+/g, ' ')); } catch (e) { return s; }
  }

  // parseQuery turns a query string into Next's req.query shape: a repeated
  // key becomes an array.
  function parseQuery(search) {
    var out = {};
    var s = String(search || '');
    if (s.charAt(0) === '?') s = s.slice(1);
    if (!s) return out;
    var parts = s.split('&');
    for (var i = 0; i < parts.length; i++) {
      if (!parts[i]) continue;
      var eq = parts[i].indexOf('=');
      var k = decode(eq < 0 ? parts[i] : parts[i].slice(0, eq));
      var v = eq < 0 ? '' : decode(parts[i].slice(eq + 1));
      if (Object.prototype.hasOwnProperty.call(out, k)) {
        if (Array.isArray(out[k])) out[k].push(v); else out[k] = [out[k], v];
      } else out[k] = v;
    }
    return out;
  }

  function parseCookies(header) {
    var out = {};
    var parts = String(header || '').split(';');
    for (var i = 0; i < parts.length; i++) {
      var eq = parts[i].indexOf('=');
      if (eq <= 0) continue;
      var name = parts[i].slice(0, eq).trim();
      if (!name || Object.prototype.hasOwnProperty.call(out, name)) continue;
      var v = parts[i].slice(eq + 1).trim();
      if (v.charAt(0) === '"' && v.charAt(v.length - 1) === '"') v = v.slice(1, -1);
      try { v = decodeURIComponent(v); } catch (e) {}
      out[name] = v;
    }
    return out;
  }

  // catchAllNames lists the catch-all segments ([...slug], [[...slug]]) of a
  // route file path.
  function catchAllNames(file) {
    var out = {};
    var re = /\[\[?\.\.\.([^\]]+)\]\]?/g, m;
    while ((m = re.exec(String(file || ''))) !== null) out[m[1]] = true;
    return out;
  }

  // The query of a request: the URL's search parameters, then the dynamic
  // route parameters of the route file (Next lets the route segment win).
  // Catch-all params are arrays, as in Next.
  function query(url, params, file) {
    var q = String(url || '');
    var at = q.indexOf('?');
    var out = parseQuery(at < 0 ? '' : q.slice(at + 1).split('#')[0]);
    var catchAll = catchAllNames(file);
    if (params) {
      for (var k in params) {
        if (!Object.prototype.hasOwnProperty.call(params, k)) continue;
        var v = params[k];
        if (catchAll[k] && typeof v === 'string') v = v === '' ? [] : v.split('/');
        out[k] = v;
      }
    }
    return out;
  }

  var UNITS = { b: 1, kb: 1024, mb: 1024 * 1024, gb: 1024 * 1024 * 1024 };
  function sizeBytes(v) {
    if (typeof v === 'number') return v;
    var m = /^\s*(\d+(?:\.\d+)?)\s*(b|kb|mb|gb)?\s*$/i.exec(String(v || ''));
    if (!m) return 1024 * 1024;
    return Math.floor(parseFloat(m[1]) * UNITS[(m[2] || 'b').toLowerCase()]);
  }

  // bodyConfig reads export const config = { api: { bodyParser } }: false
  // leaves the body unread; { sizeLimit } bounds it (default 1mb).
  function bodyConfig(mod) {
    var api = mod && mod.config && mod.config.api;
    var bp = api ? api.bodyParser : undefined;
    if (bp === false) return { parse: false, limit: 0 };
    var limit = bp && typeof bp === 'object' && bp.sizeLimit !== undefined ? sizeBytes(bp.sizeLimit) : 1024 * 1024;
    return { parse: true, limit: limit };
  }

  function mediaType(ct) {
    return String(ct || 'text/plain').split(';')[0].trim().toLowerCase();
  }

  // parseBody gives Next's req.body: JSON and urlencoded bodies parsed, any
  // other type as the text.
  function parseBody(text, contentType) {
    var type = mediaType(contentType);
    if (type === 'application/json' || type === 'application/ld+json') {
      if (text.length === 0) return {};
      try { return JSON.parse(text); } catch (e) {
        var err = new Error('Invalid JSON');
        err.krateStatus = 400;
        throw err;
      }
    }
    if (type === 'application/x-www-form-urlencoded') return parseQuery(text);
    return text;
  }

  function isBytes(v) {
    return v != null && typeof v === 'object' && (v instanceof Uint8Array || v instanceof ArrayBuffer);
  }

  // decorateResponse adds the Next helpers a Node ServerResponse lacks.
  function decorateResponse(res) {
    if (typeof res.status !== 'function') {
      res.status = function (code) { res.statusCode = code; return res; };
    }
    var send = function (body) {
      if (body === undefined || body === null) { res.end(); return res; }
      if (res.statusCode === 204 || res.statusCode === 304) {
        res.removeHeader('content-type');
        res.removeHeader('content-length');
        res.removeHeader('transfer-encoding');
        res.end();
        return res;
      }
      if (isBytes(body)) {
        if (!res.getHeader('content-type')) res.setHeader('Content-Type', 'application/octet-stream');
        res.end(body);
        return res;
      }
      var t = typeof body;
      if (t === 'object' || t === 'number' || t === 'boolean') {
        res.setHeader('Content-Type', 'application/json; charset=utf-8');
        res.end(JSON.stringify(body));
        return res;
      }
      if (!res.getHeader('content-type')) res.setHeader('Content-Type', 'text/plain; charset=utf-8');
      res.end(String(body));
      return res;
    };
    res.send = send;
    res.json = function (body) { res.setHeader('Content-Type', 'application/json; charset=utf-8'); return send(JSON.stringify(body)); };
    res.redirect = function (status, url) {
      if (typeof status === 'string') { url = status; status = 307; }
      if (typeof status !== 'number' || typeof url !== 'string') {
        throw new Error('Invalid redirect arguments. Please use a single argument URL, e.g. res.redirect(\'/destination\') or use a status code and URL, e.g. res.redirect(307, \'/destination\').');
      }
      res.statusCode = status;
      res.setHeader('Location', url);
      res.setHeader('Content-Type', 'text/plain; charset=utf-8');
      res.end(url);
      return res;
    };
    return res;
  }

  // reject answers a request the helpers refuse (413, a bad JSON body).
  function reject(res, status, message) {
    res.statusCode = status;
    res.setHeader('Content-Type', 'text/plain; charset=utf-8');
    res.end(message);
  }

  G.__krateNextAPI = {
    reject: reject,
    parseQuery: parseQuery,
    parseCookies: parseCookies,
    query: query,
    bodyConfig: bodyConfig,
    parseBody: parseBody,
    decorateResponse: decorateResponse
  };
})();
