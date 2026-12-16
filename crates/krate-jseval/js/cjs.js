// CommonJS support: require() for CommonJS files, JSON, Node built-ins and
// (outside module loading) ES modules. The host resolves specifiers
// (__krateHostResolve), compiles CommonJS files to wrapper functions
// (__krateHostLoad) and imports ES modules synchronously
// (__krateHostImportSync). Modules are cached by resolved path.
(function (G) {
  'use strict';
  var resolveHost = G.__krateHostResolve, loadHost = G.__krateHostLoad;
  var importHost = G.__krateHostImportSync, builtinError = G.__krateHostBuiltinError;
  var hasOwn = Object.prototype.hasOwnProperty;
  var cache = Object.create(null);

  function builtin(name) {
    var shims = G.__krateNodeShims;
    if (shims && hasOwn.call(shims, name)) return shims[name];
    throw new Error(builtinError(name));
  }
  function dirOf(id) {
    var i = Math.max(id.lastIndexOf('/'), id.lastIndexOf('\\'));
    return i <= 0 ? id.slice(0, i + 1) || '/' : id.slice(0, i);
  }
  function load(id) {
    if (id.slice(0, 5) === 'node:') return builtin(id.slice(5));
    var c = cache[id];
    if (c) return c.exports;
    var r = loadHost(id);
    if (r.kind === 'json') {
      var jm = { id: id, filename: id, exports: JSON.parse(r.text), loaded: true };
      cache[id] = jm;
      return jm.exports;
    }
    if (r.kind === 'asset') return {};
    if (r.kind === 'esm') return importHost(id);
    var module = { id: id, filename: id, exports: {}, loaded: false, children: [], paths: [] };
    cache[id] = module;
    try {
      r.fn.call(module.exports, module.exports, requireFrom(id), module, id, dirOf(id));
    } catch (e) {
      delete cache[id];
      throw e;
    }
    module.loaded = true;
    return module.exports;
  }
  function requireFrom(from) {
    function require(spec) { return load(resolveHost(String(spec), from)); }
    require.resolve = function (spec) { return resolveHost(String(spec), from); };
    require.cache = cache;
    return require;
  }

  Object.defineProperty(G, '__krateRequireFrom', { value: requireFrom, configurable: true });
  Object.defineProperty(G, '__krateCjsLoad', { value: load, configurable: true });
  Object.defineProperty(G, '__krateCjsForget', { value: function (id) { delete cache[id]; }, configurable: true });
})(globalThis);
