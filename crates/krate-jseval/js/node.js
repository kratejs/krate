// Node built-ins provided for config evaluation (node:path, node:url,
// node:fs, node:os). Ported from the Go evaluator's nodeshims.go. ES module
// imports and require() both read the objects on __krateNodeShims; the fs
// and os ones call host functions (__krateFs*, __krateOS).
(function (G) {
  'use strict';

  function normalizeArray(parts, allowAbove) {
    var res = [];
    for (var i = 0; i < parts.length; i++) {
      var p = parts[i];
      if (!p || p === '.') continue;
      if (p === '..') {
        if (res.length && res[res.length - 1] !== '..') res.pop();
        else if (allowAbove) res.push('..');
      } else res.push(p);
    }
    return res;
  }
  function isAbsolute(p) { return p.charAt(0) === '/'; }
  function normalize(p) {
    var abs = isAbsolute(p);
    var trail = p.slice(-1) === '/';
    var out = normalizeArray(p.split('/'), !abs).join('/');
    if (!out && !abs) out = '.';
    if (out && trail) out += '/';
    return (abs ? '/' : '') + out;
  }
  function join() {
    var parts = [];
    for (var i = 0; i < arguments.length; i++) { if (arguments[i]) parts.push(arguments[i]); }
    return parts.length ? normalize(parts.join('/')) : '.';
  }
  function resolve() {
    var resolved = '', abs = false;
    for (var i = arguments.length - 1; i >= -1 && !abs; i--) {
      var p = i >= 0 ? arguments[i] : G.__krateCwd || '/';
      if (!p) continue;
      resolved = p + '/' + resolved;
      abs = p.charAt(0) === '/';
    }
    var out = normalizeArray(resolved.split('/'), !abs).join('/');
    return ((abs ? '/' : '') + out) || '.';
  }
  function dirname(p) {
    var i = p.replace(/\/+$/, '').lastIndexOf('/');
    if (i < 0) return '.';
    if (i === 0) return '/';
    return p.slice(0, i);
  }
  function basename(p, ext) {
    var b = p.replace(/\/+$/, '');
    b = b.slice(b.lastIndexOf('/') + 1);
    if (ext && b.slice(-ext.length) === ext && b !== ext) b = b.slice(0, -ext.length);
    return b;
  }
  function extname(p) {
    var b = basename(p);
    var i = b.lastIndexOf('.');
    return i <= 0 ? '' : b.slice(i);
  }
  function relative(from, to) {
    var f = resolve(from).split('/').filter(Boolean), t = resolve(to).split('/').filter(Boolean);
    var i = 0;
    while (i < f.length && i < t.length && f[i] === t[i]) i++;
    return f.slice(i).map(function () { return '..'; }).concat(t.slice(i)).join('/');
  }
  var path = { sep: '/', delimiter: ':', isAbsolute: isAbsolute, normalize: normalize, join: join, resolve: resolve, dirname: dirname, basename: basename, extname: extname, relative: relative };
  path.posix = path;

  function fileURLToPath(u) {
    var p = String(u && u.href ? u.href : u).replace(/^file:\/\//, '');
    try { p = decodeURIComponent(p); } catch (e) {}
    if (p.charAt(0) === '/' && p.charAt(2) === ':' && /[A-Za-z]/.test(p.charAt(1))) p = p.slice(1);
    return p;
  }
  function pathToFileURL(p) {
    p = String(p);
    if (!isAbsolute(p) && !/^[A-Za-z]:/.test(p)) p = resolve(p);
    var href = 'file://' + (p.charAt(0) === '/' ? '' : '/') + encodeURI(p).replace(/\?/g, '%3F').replace(/#/g, '%23');
    return new G.URL(href);
  }
  var url = { fileURLToPath: fileURLToPath, pathToFileURL: pathToFileURL, URL: G.URL, URLSearchParams: G.URLSearchParams };

  function enoent(op, p) { var e = new Error("ENOENT: no such file or directory, " + op + " '" + p + "'"); e.code = 'ENOENT'; return e; }
  function readFileSync(p) {
    var r = G.__krateFsRead(String(p));
    if (r === null || r === undefined) throw enoent('open', p);
    return r;
  }
  function existsSync(p) { return G.__krateFsExists(String(p)) === 1; }
  function readdirSync(p, options) {
    // This shim returns names only. Let build-time evaluators that support
    // Node retry there when the caller needs real Dirents or recursion.
    if (options && (options.withFileTypes || options.recursive)) {
      throw new Error('Node built-in fs.readdirSync needs Node.js for directory entries or recursion');
    }
    var r = G.__krateFsReaddir(String(p));
    if (r === null || r === undefined) throw enoent('scandir', p);
    return r;
  }
  function statSync(p, opts) {
    var kind = G.__krateFsStat(String(p));
    if (kind === null || kind === undefined) {
      if (opts && opts.throwIfNoEntry === false) return undefined;
      throw enoent('stat', p);
    }
    return { isFile: function () { return kind === 'f'; }, isDirectory: function () { return kind === 'd'; }, isSymbolicLink: function () { return false; } };
  }
  var fs = { readFileSync: readFileSync, existsSync: existsSync, readdirSync: readdirSync, statSync: statSync, lstatSync: statSync };

  var info = G.__krateOS || {};
  var os = {
    EOL: info.eol,
    platform: function () { return info.platform; },
    type: function () { return info.type; },
    arch: function () { return info.arch; },
    homedir: function () { return info.homedir; },
    tmpdir: function () { return info.tmpdir; },
    cpus: function () { var out = []; for (var i = 0; i < info.cpus; i++) out.push({ model: '', speed: 0 }); return out; }
  };

  Object.defineProperty(G, '__krateNodeShims', { value: { path: path, url: url, fs: fs, os: os }, configurable: true });
})(globalThis);
