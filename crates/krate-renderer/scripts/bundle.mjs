// Bundles the two sides of the browser differential
// (tests/browser_differential.rs).
//
// Usage: node bundle.mjs <plan.json>
//
// React side: the fixture rendered by React 19 with createRoot, bundled
// exactly as packages/compiler/internal/build/react_browser_diff_test.go
// does (esbuild, automatic JSX, production React from
// packages/react-oracle).
//
// Krate side: the hydration entry the Rust compiler generated. Source
// modules (.tsx/.ts under the fixture tree) load as their compiled client
// modules; "krate:runtime" resolves to a generated entry that re-exports
// the runtime names the page uses from the runtime's ES modules
// (packages/runtime/dist), and "krate:client" to the client helpers.
// React itself must never be bundled on this side.
import fs from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";
import { createRequire } from "node:module";

const [planPath] = process.argv.slice(2);
if (!planPath) {
  console.error("usage: bundle.mjs <plan.json>");
  process.exit(2);
}
const plan = JSON.parse(fs.readFileSync(planPath, "utf8"));
const require = createRequire(path.join(plan.repo, "packages", "runtime", "package.json"));
const esbuild = require("esbuild");

const reactPkg = /^(react|react-dom|scheduler)(\/.*)?$/;

async function bundleReact(fx) {
  const hydrate = fx.name === "r18/hook_useid";
  const imports = `import App from ${JSON.stringify(fx.fixture)};
import { createElement } from "react";`;
  if (hydrate) {
    const server = path.join(fx.out, "server.cjs");
    await esbuild.build({
      stdin: { contents: `${imports}
        import { renderToString } from "react-dom/server";
        module.exports = renderToString(createElement(App));`, resolveDir: plan.oracle, loader: "tsx" },
      bundle: true, platform: "node", jsx: "automatic", outfile: server,
      alias: { react: path.join(plan.oracle, "node_modules/react"), "react-dom": path.join(plan.oracle, "node_modules/react-dom") },
      define: { "process.env.NODE_ENV": '"production"' },
    });
    const index = path.join(fx.out, "index.html");
    const { default: markup } = await import(pathToFileURL(server).href);
    fs.writeFileSync(index, fs.readFileSync(index, "utf8").replace('<div id="root"></div>', () => `<div id="root">${markup}</div>`));
  }
  const entry = `${imports}
import { createRoot, hydrateRoot } from "react-dom/client";
const root = document.getElementById("root");
${hydrate ? "hydrateRoot(root, createElement(App));" : "createRoot(root).render(createElement(App));"}`;
  await esbuild.build({
    stdin: { contents: entry, resolveDir: path.dirname(fx.fixture), loader: "tsx", sourcefile: "entry.tsx" },
    bundle: true,
    write: true,
    format: "iife",
    platform: "browser",
    target: "es2020",
    jsx: "automatic",
    jsxImportSource: "react",
    define: { "process.env.NODE_ENV": '"production"' },
    logLevel: "silent",
    outfile: path.join(fx.out, "app.js"),
    plugins: [
      {
        name: "react-oracle",
        setup(b) {
          b.onResolve({ filter: reactPkg }, async (args) => {
            if (args.pluginData === "oracle" || args.importer.replaceAll("\\", "/").includes("/node_modules/")) return undefined;
            const r = await b.resolve(args.path, { resolveDir: plan.oracle, kind: args.kind, pluginData: "oracle" });
            if (r.errors.length) return { errors: r.errors };
            return { path: r.path };
          });
        },
      },
    ],
  });
}

async function bundleKrate(fx) {
  const modules = fx.modules;
  await esbuild.build({
    entryPoints: [fx.entry],
    bundle: true,
    write: true,
    format: "iife",
    platform: "browser",
    target: "es2020",
    logLevel: "silent",
    outfile: path.join(fx.out, "app.js"),
    plugins: [
      {
        name: "krate-client",
        setup(b) {
          // The compact runtime is the helpers, the runtime and what the
          // runtime's own modules take from signal.js.
          b.onResolve({ filter: /^(krate:runtime|@krate\/runtime)$/ }, () => ({ path: fx.compact || fx.runtime }));
          b.onResolve({ filter: /^krate:client$/ }, () => ({ path: fx.compact || plan.prelude }));
          // Direct code.
          if (fx.ids) b.onResolve({ filter: /^krate:(direct|action|compact)([/-]|$)/ }, (args) => ({ path: fx.ids[args.path] }));
          const signals = fx.compact || (fx.ids && fx.ids["krate:direct/signals"]);
          if (signals) b.onResolve({ filter: /^\.\/signal\.js$/ }, () => ({ path: signals }));
          b.onResolve({ filter: reactPkg }, (args) => ({
            errors: [{ text: `${args.importer} imports ${args.path}: React must not be bundled on the Krate side` }],
          }));
          b.onLoad({ filter: /\.(tsx|ts|jsx)$/ }, (args) => {
            const gen = modules[args.path];
            if (!gen) return undefined;
            return { contents: fs.readFileSync(gen, "utf8"), loader: "js", resolveDir: path.dirname(args.path) };
          });
        },
      },
    ],
  });
}

const errors = {};
async function run(list, fn) {
  const queue = list.slice();
  const workers = Array.from({ length: Math.min(8, queue.length) }, async () => {
    while (queue.length) {
      const fx = queue.shift();
      try {
        await fn(fx);
      } catch (err) {
        errors[fx.side + ":" + fx.name] = String((err && err.message) || err);
      }
    }
  });
  await Promise.all(workers);
}

await run(plan.react.map((f) => ({ ...f, side: "react" })), bundleReact);
await run(plan.krate.map((f) => ({ ...f, side: "krate" })), bundleKrate);
fs.writeFileSync(plan.result, JSON.stringify(errors, null, 1));
