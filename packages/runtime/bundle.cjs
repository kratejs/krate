#!/usr/bin/env node
/**
 * Builds the client-side IIFE bundles (krate-runtime.js / krate-hydrate.js)
 * with esbuild: TypeScript compilation, tree-shaking, and minification in one
 * step. The bundles attach every exported API directly onto `window` so the
 * compiler's generated hydration scripts (and SPA router) can reference them
 * as globals.
 *
 * - krate-runtime.js - signals + DOM + JSX runtime + SPA router
 * - krate-hydrate.js - same minus the JSX runtime (used for SSG hydration)
 * - krate-hydrate-lite.js - hydration without the SPA router (`spa: false`)
 * - krate-suspense.js - Suspense, use(), lazy hydration chunks and async
 *   transitions. The compiler appends it to the runtime chunk only for sites
 *   whose hydration code uses them; it reads signals and slot helpers from the
 *   globals of the hydration bundle instead of bundling a second copy.
 *
 * - krate-core.js + krate-f-*.js + krate-features.json - the same hydration
 *   runtime split into a core and optional feature bundles (SPA router,
 *   class helpers, server actions, error boundaries/class components). The
 *   compiler assembles only the features a site's hydration code references
 *   (see packages/compiler/internal/build/runtime_features.go); the full
 *   bundles above remain the fallback for dev mode and unknown code. The
 *   manifest also lists the ES modules (tsc output in dist/) behind each
 *   piece; a compiler that knows them bundles the runtime per site from
 *   those modules instead (runtime_shake.go), and the prebuilt pieces are
 *   the fallback for older compilers.
 *
 * esbuild minification here is complemented by the compiler, which re-minifies
 * the shared chunk with its embedded esbuild when writing dist/chunks/.
 */
const esbuild = require('esbuild');

const RUNTIME_ENTRY = `
export * from './src/signal';
export * from './src/effects';
export * from './src/dom';
export * from './src/list';
export * from './src/slots';
export * from './src/resource';
export * from './src/resource-options';
export * from './src/jsx-runtime';
export * from './src/router';
export * from './src/navigation';
export * from './src/class-helpers';
export * from './src/context';
export * from './src/hook-args';
export * from './src/storage';
export * from './src/boundary';
export * from './src/class-component';
export * from './src/actions';
export * from './src/use-id';
export * from './src/hints';
export * from './src/highlight-bind';
`;

const HYDRATE_ENTRY = `
export * from './src/signal';
export * from './src/effects';
export * from './src/dom';
export * from './src/list';
export * from './src/slots';
export * from './src/resource';
export * from './src/resource-options';
export * from './src/router';
export * from './src/navigation';
export * from './src/class-helpers';
export * from './src/context';
export * from './src/hook-args';
export * from './src/storage';
export * from './src/boundary';
export * from './src/class-component';
export * from './src/actions';
export * from './src/use-id';
export * from './src/hints';
export * from './src/highlight-bind';
`;

// Lite hydration bundle for sites with the SPA router disabled. It keeps the
// public navigation API as full-page navigation stubs.
const LITE_ENTRY = `
export * from './src/signal';
export * from './src/effects';
export * from './src/dom';
export * from './src/list';
export * from './src/slots';
export * from './src/resource';
export * from './src/resource-options';
export * from './src/router-lite';
export * from './src/navigation';
export * from './src/class-helpers';
export * from './src/context';
export * from './src/hook-args';
export * from './src/storage';
export * from './src/boundary';
export * from './src/class-component';
export * from './src/actions';
export * from './src/use-id';
export * from './src/hints';
export * from './src/highlight-bind';
`;

const SUSPENSE_ENTRY = `export * from './src/suspense';`;

// Modules the suspense bundle shares with the hydration bundle. They resolve
// to the window globals the hydration bundle installed, so there is a single
// signal graph.
const SHARED_GLOBALS = {
  signal: ['createSignal', 'createEffect', 'onCleanup', 'krateGetOwner', 'krateSetOwner', 'krateOnDispose', 'krateCurrentScope'],
};

const sharedGlobalsPlugin = {
  name: 'krate-shared-globals',
  setup(build) {
    build.onResolve({ filter: /^\.\/(signal)(\.js)?$/ }, (args) => ({
      path: args.path.replace(/^\.\//, '').replace(/\.js$/, ''),
      namespace: 'krate-global',
    }));
    build.onLoad({ filter: /.*/, namespace: 'krate-global' }, (args) => ({
      contents: SHARED_GLOBALS[args.path]
        .map((name) => `export const ${name} = (...a) => window.${name}(...a);`)
        .join('\n'),
      loader: 'js',
    }));
  },
};

// Core of the split runtime: everything the other pieces build on. refs,
// events and portal are exported too, because feature bundles import them
// from the shared window globals.
// hook-args holds krateParam, which the compiler emits into every custom hook
// that takes an argument.
const CORE_MODULES = ['signal', 'effects', 'dom', 'slots', 'resource', 'resource-options', 'context', 'storage', 'hook-args', 'use-id', 'hints', 'refs', 'events', 'portal'];
const CORE_ENTRY = CORE_MODULES.map((m) => `export * from './src/${m}';`).join('\n');

// Optional features. A feature bundle imports core modules through window
// globals (one signal graph) and is appended after krate-core.js.
const FEATURES = {
  router: { file: 'krate-f-router.js', modules: ['router'] },
  'router-lite': { file: 'krate-f-router-lite.js', modules: ['router-lite'] },
  navigation: { file: 'krate-f-navigation.js', modules: ['navigation'] },
  helpers: { file: 'krate-f-helpers.js', modules: ['class-helpers'] },
  list: { file: 'krate-f-list.js', modules: ['list'] },
  actions: { file: 'krate-f-actions.js', modules: ['actions'] },
  classes: { file: 'krate-f-classes.js', modules: ['boundary', 'class-component'] },
  highlight: { file: 'krate-f-highlight.js', modules: ['highlight-bind'] },
};

async function exportNames(entry) {
  const result = await esbuild.build({
    stdin: { contents: entry, resolveDir: __dirname, sourcefile: 'krate-exports.ts' },
    bundle: true,
    write: false,
    format: 'esm',
    metafile: true,
    outfile: 'exports.js',
    logLevel: 'silent',
  });
  return Object.values(result.metafile.outputs)[0].exports.slice().sort();
}

// Resolves './signal'-style imports of core modules to window globals.
function coreGlobalsPlugin(coreExports) {
  return {
    name: 'krate-core-globals',
    setup(build) {
      build.onResolve({ filter: /^\.\/[a-z-]+(\.js)?$/ }, (args) => {
        const name = args.path.replace(/^\.\//, '').replace(/\.js$/, '');
        if (!coreExports[name]) return null;
        return { path: name, namespace: 'krate-core-global' };
      });
      build.onLoad({ filter: /.*/, namespace: 'krate-core-global' }, (args) => ({
        contents: coreExports[args.path].map((n) => `export const ${n} = /* @__PURE__ */ (() => window.${n})();`).join('\n'),
        loader: 'js',
      }));
    },
  };
}

// The navigation hooks import the router. The lite bundle has no SPA router,
// so they read router-lite there.
const liteRouterPlugin = {
  name: 'krate-lite-router',
  setup(build) {
    build.onResolve({ filter: /^\.\/router(\.js)?$/ }, () => ({ path: require('node:path').join(__dirname, 'src', 'router-lite.ts') }));
  },
};

// Names the router and router-lite share; the navigation feature reads them
// from whichever router the page loaded.
const ROUTER_GLOBALS = ['getNavigationState', 'subscribeNavigation', 'krateRouter'];

// Dev-only overlay (dock, panel, error overlay, command menu, component
// inspector; src/dev/). Loaded by `krate dev` only, never in production.
const DEV_ENTRY = `import './src/dev-overlay';`;

// Island-preserving router swaps. The compiler appends this file to the island
// loader chunk, so only pages with islands ship it; the router uses it through
// window.__krateIslandSwap when it is there.
const ISLAND_SWAP_ENTRY = `import { swapPreservingIslands, unmountIslandsIn } from './src/island-swap';
window.__krateIslandSwap = { swap: swapPreservingIslands, unmount: unmountIslandsIn };`;

async function buildIslandSwap() {
  const result = await esbuild.build({
    stdin: { contents: ISLAND_SWAP_ENTRY, resolveDir: __dirname, sourcefile: 'krate-island-swap.ts' },
    bundle: true,
    write: false,
    format: 'iife',
    minify: true,
    target: 'es2020',
    charset: 'utf8',
    logLevel: 'silent',
  });
  const fs = require('node:fs');
  fs.writeFileSync(require('node:path').join(__dirname, 'dist', 'krate-island-swap.js'), result.outputFiles[0].text);
  console.log(`Built krate-island-swap.js (${(result.outputFiles[0].text.length / 1024).toFixed(1)} KB)`);
}

// Browser-only IIFE bundles never run inside a server AsyncLocalStorage
// request context, so navigation-server.ts and getRequestContext() are dead
// code there. Stubbing them lets esbuild drop ~2 KB of server-only code from
// krate-hydrate.js, krate-hydrate-lite.js, krate-runtime.js and krate-f-navigation.js.
const browserNavPlugin = {
  name: 'krate-browser-nav',
  setup(build) {
    build.onResolve({ filter: /^\.\/navigation-server(\.js)?$/ }, () => ({
      path: 'navigation-server',
      namespace: 'krate-browser-stub',
    }));
    build.onResolve({ filter: /^\.\/request-context(\.js)?$/ }, () => ({
      path: 'request-context',
      namespace: 'krate-browser-stub',
    }));
    build.onLoad({ filter: /.*/, namespace: 'krate-browser-stub' }, (args) => {
      if (args.path === 'navigation-server') {
        return { contents: 'export {};', loader: 'js' };
      }
      return {
        contents: `
export const getRequestContext = () => undefined;
export function notFound() {
  const e = new Error('NEXT_NOT_FOUND');
  e.__krateNotFound = true;
  e.digest = 'NEXT_NOT_FOUND';
  throw e;
}
function httpFallback(status) {
  const e = new Error(status === 403 ? 'NEXT_FORBIDDEN' : 'NEXT_UNAUTHORIZED');
  e.__krateHTTPStatus = status;
  e.digest = 'NEXT_HTTP_ERROR_FALLBACK;' + status;
  throw e;
}
export function forbidden() { return httpFallback(403); }
export function unauthorized() { return httpFallback(401); }
`,
        loader: 'js',
      };
    });
  },
};

async function buildBundle(outFile, entry, minify = true, plugins = [], attachExports = true) {
  let contents = entry;
  if (attachExports) {
    // Re-exporting through `globalName` makes esbuild emit an `__export` helper
    // and an `() => fn` getter thunk for every exported name (~4-6 KB). Binding
    // them directly with `Object.assign(window, { ... })` eliminates that glue
    // and avoids hundreds of Object.defineProperty calls at startup.
    const names = await exportNames(entry);
    if (names.length > 0) {
      const moduleImports = [];
      const seen = new Set();
      const lines = entry.split('\n').map((l) => l.trim()).filter(Boolean);
      const allBindings = [];
      for (let i = 0; i < lines.length; i++) {
        const m = /^export \* from ['"]([^'"]+)['"];?$/.exec(lines[i]);
        if (!m) {
          moduleImports.push(lines[i]);
          continue;
        }
        const modNames = await exportNames(lines[i]);
        const picked = modNames.filter((n) => !seen.has(n));
        if (picked.length === 0) continue;
        for (const n of picked) seen.add(n);
        const specifiers = picked.map((n) => `${n} as _e${allBindings.length + picked.indexOf(n)}`);
        const base = allBindings.length;
        for (let j = 0; j < picked.length; j++) allBindings.push(`${picked[j]}:_e${base + j}`);
        moduleImports.push(`import { ${specifiers.join(', ')} } from '${m[1]}';`);
      }
      if (allBindings.length > 0) {
        contents = `${moduleImports.join('\n')}\nObject.assign(window,{${allBindings.join(',')}});\n`;
      }
    }
  }
  const result = await esbuild.build({
    plugins: [...plugins, browserNavPlugin],
    stdin: { contents, resolveDir: __dirname, sourcefile: 'krate-entry.ts' },
    bundle: true,
    write: false,
    format: 'iife',
    minify,
    treeShaking: true,
    // Matches the .browserslistrc baseline (ES2020); the compiler emits ES2020
    // for hydration chunks and workers too.
    target: 'es2020',
    charset: 'utf8',
    logLevel: 'silent',
  });
  const fs = require('node:fs');
  fs.writeFileSync(require('node:path').join(__dirname, 'dist', outFile), result.outputFiles[0].text);
  console.log(`Built ${outFile} (${(result.outputFiles[0].text.length / 1024).toFixed(1)} KB)`);
}

async function buildSplitRuntime() {
  const fs = require('node:fs');
  const path = require('node:path');
  const coreExports = {};
  for (const m of CORE_MODULES) coreExports[m] = await exportNames(`export * from './src/${m}';`);
  const featureGlobals = { ...coreExports, router: ROUTER_GLOBALS };
  await buildBundle('krate-core.js', CORE_ENTRY);
  // `full` lists every export of the full hydration bundle. The compiler's
  // tests compare it with the core and feature exports so a name the emitter
  // generates cannot go missing from the trimmed runtime.
  // `modules` lists the ES modules (tsc output in dist/) behind each piece
  // and `esm` the exports of each module. The compiler bundles a production
  // runtime from them that defines only what a site's code references.
  const js = (m) => `${m}.js`;
  const manifest = {
    version: 1,
    core: { file: 'krate-core.js', exports: await exportNames(CORE_ENTRY), modules: CORE_MODULES.map(js) },
    full: await exportNames(HYDRATE_ENTRY),
    features: {},
    suspense: { file: 'krate-suspense.js', exports: await exportNames(SUSPENSE_ENTRY), modules: ['suspense.js'] },
    esm: {},
  };
  for (const m of CORE_MODULES) manifest.esm[js(m)] = coreExports[m];
  for (const [name, f] of Object.entries(FEATURES)) {
    const entry = f.modules.map((m) => `export * from './src/${m}';`).join('\n');
    await buildBundle(f.file, entry, true, [coreGlobalsPlugin(f.modules.includes('navigation') ? featureGlobals : coreExports)]);
    manifest.features[name] = { file: f.file, exports: await exportNames(entry), modules: f.modules.map(js) };
    for (const m of f.modules) manifest.esm[js(m)] = await exportNames(`export * from './src/${m}';`);
  }
  manifest.esm['suspense.js'] = manifest.suspense.exports;
  // The router API of a runtime that loads the router as a separate chunk
  // (router-facade.ts); the compiler bundles it in place of router.js then.
  manifest.esm['router-facade.js'] = await exportNames(`export * from './src/router-facade';`);
  fs.writeFileSync(path.join(__dirname, 'dist', 'krate-features.json'), JSON.stringify(manifest, null, 1) + '\n');
}

async function main() {
  const fs = require('node:fs');
  const path = require('node:path');
  fs.mkdirSync(path.join(__dirname, 'dist'), { recursive: true });
  await buildBundle('krate-runtime.js', RUNTIME_ENTRY);
  await buildBundle('krate-hydrate.js', HYDRATE_ENTRY);
  await buildBundle('krate-hydrate-lite.js', LITE_ENTRY, true, [liteRouterPlugin]);
  await buildBundle('krate-suspense.js', SUSPENSE_ENTRY, true, [sharedGlobalsPlugin]);
  await buildSplitRuntime();
  await buildBundle('krate-dev.js', DEV_ENTRY, true, [], false);
  await buildIslandSwap();
  // Opt-in typing bridge (@krate/runtime/react-types): a hand-written .d.ts
  // that tsc does not emit, plus an empty module for the "default" condition.
  fs.copyFileSync(path.join(__dirname, 'types', 'react-types.d.ts'), path.join(__dirname, 'dist', 'react-types.d.ts'));
  fs.writeFileSync(path.join(__dirname, 'dist', 'react-types.js'), 'export {};\n');
  console.log('Runtime bundled! (krate-runtime.js + krate-hydrate.js + krate-hydrate-lite.js + krate-suspense.js + krate-dev.js)');
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
