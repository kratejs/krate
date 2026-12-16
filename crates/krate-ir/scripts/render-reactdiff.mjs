// Renders the React differential fixtures with React and writes the golden
// used by tests/react_differential.rs.
//
// Usage (from the repository root, after pnpm install):
//   node crates/krate-ir/scripts/render-reactdiff.mjs
//
// Each fixture is transformed with esbuild (automatic JSX runtime, as the Go
// differential test does) and rendered with renderToStaticMarkup from
// packages/react-oracle. Modules are imported from data: URLs whose react
// imports point at the oracle's copy, so nothing is written to disk except
// the golden.

import { execFileSync } from "node:child_process";
import { readdirSync, readFileSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const root = resolve(here, "../../..");
const fixtures = join(root, "packages/compiler/internal/build/testdata/reactdiff");
const oracle = join(root, "packages/react-oracle");
const golden = join(here, "../tests/fixtures/reactdiff.json");
const esbuild = join(root, "node_modules/.bin/esbuild");

const requireOracle = createRequire(join(oracle, "package.json"));
const reactPath = (spec) => pathToFileURL(requireOracle.resolve(spec)).href;
const React = await import(reactPath("react"));
const { renderToStaticMarkup } = await import(reactPath("react-dom/server"));
const jsxRuntime = reactPath("react/jsx-runtime");

const out = {};
for (const file of readdirSync(fixtures).filter((f) => f.endsWith(".tsx")).sort()) {
  const name = file.slice(0, -4);
  const src = readFileSync(join(fixtures, file), "utf8");
  const code = execFileSync(
    esbuild,
    ["--loader=tsx", "--format=esm", "--jsx=automatic", "--jsx-import-source=react", `--sourcefile=${file}`],
    { input: src, encoding: "utf8" },
  );
  const linked = code.replaceAll('"react/jsx-runtime"', JSON.stringify(jsxRuntime));
  if (/from\s+"react[^"]*"/.test(linked.replaceAll(JSON.stringify(jsxRuntime), ""))) {
    throw new Error(`${name}: unexpected react import`);
  }
  const mod = await import("data:text/javascript," + encodeURIComponent(linked));
  out[name] = renderToStaticMarkup(React.createElement(mod.default));
}
writeFileSync(golden, JSON.stringify(out, null, 2) + "\n");
console.log(`wrote ${Object.keys(out).length} fixtures to ${golden}`);
