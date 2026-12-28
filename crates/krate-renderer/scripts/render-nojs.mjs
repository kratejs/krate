// Renders the browser differential fixtures that use class components,
// React.lazy or useId with React's server renderer, and writes the golden
// used by tests/nojs.rs: what a page shows without JavaScript.
//
// Usage (from the repository root, after pnpm install):
//   node crates/krate-renderer/scripts/render-nojs.mjs
//
// Each fixture (packages/compiler/internal/build/testdata/reactbrowser
// r18/ and r19/) is bundled with esbuild (automatic JSX, its ../lib imports
// inlined, React left external) and rendered with renderToStaticMarkup from
// packages/react-oracle, as the krate-ir golden is. Fixtures that expect a
// build diagnostic are skipped (the page does not build); one whose server
// render throws is recorded as null. Nothing is written but the golden.

import { readdirSync, readFileSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const root = resolve(here, "../../..");
const fixtures = join(root, "packages/compiler/internal/build/testdata/reactbrowser");
const oracle = join(root, "packages/react-oracle");
const golden = join(here, "../tests/fixtures/nojs.json");

// Keep in sync with USES_FEATURES in tests/nojs.rs.
const usesFeatures = /extends\s+(React\.)?(Pure)?Component\b|\blazy\(|\buseId\(/;

const esbuild = createRequire(join(root, "packages/runtime/package.json"))("esbuild");
const requireOracle = createRequire(join(oracle, "package.json"));
const url = (spec) => pathToFileURL(requireOracle.resolve(spec)).href;
const React = await import(url("react"));
const { renderToStaticMarkup } = await import(url("react-dom/server"));
const reactUrls = {
  react: url("react"),
  "react/jsx-runtime": url("react/jsx-runtime"),
  "react-dom": url("react-dom"),
};

const out = {};
for (const area of ["r18", "r19"]) {
  for (const file of readdirSync(join(fixtures, area)).filter((f) => f.endsWith(".tsx")).sort()) {
    const path = join(fixtures, area, file);
    if (!usesFeatures.test(readFileSync(path, "utf8"))) continue;
    const spec = JSON.parse(readFileSync(path.replace(/\.tsx$/, ".steps.json"), "utf8"));
    if (spec.expectBuildDiagnostic) continue;
    const name = `${area}/${file.slice(0, -4)}`;
    const result = await esbuild.build({
      entryPoints: [path],
      bundle: true,
      write: false,
      format: "esm",
      platform: "node",
      jsx: "automatic",
      jsxImportSource: "react",
      external: Object.keys(reactUrls),
      logLevel: "silent",
    });
    let code = result.outputFiles[0].text;
    for (const [spec, href] of Object.entries(reactUrls)) {
      code = code.replaceAll(`from "${spec}"`, `from ${JSON.stringify(href)}`);
    }
    if (/from\s+"react[^"]*"/.test(code)) throw new Error(`${name}: unexpected react import`);
    const mod = await import("data:text/javascript," + encodeURIComponent(code));
    try {
      out[name] = renderToStaticMarkup(React.createElement(mod.default));
    } catch (err) {
      console.error(`${name}: server render throws: ${err.message}`);
      out[name] = null;
    }
  }
}
writeFileSync(golden, JSON.stringify(out, null, 2) + "\n");
console.log(`wrote ${Object.keys(out).length} fixtures to ${golden}`);
