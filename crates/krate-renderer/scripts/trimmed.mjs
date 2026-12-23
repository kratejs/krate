// Builds pages against a trimmed runtime (only the prebuilt pieces the
// compiler selected) and checks them in Chromium
// (tests/trimmed_runtime.rs).
//
// Usage: node trimmed.mjs <plan.json>
//
// Each page's client code is bundled with "krate:runtime" resolved to the
// window globals the prebuilt pieces define, so a missing feature piece
// shows up as an undefined runtime function in the browser.
import fs from "node:fs";
import http from "node:http";
import path from "node:path";
import { createRequire } from "node:module";

const plan = JSON.parse(fs.readFileSync(process.argv[2], "utf8"));
const runtimeRequire = createRequire(path.join(plan.repo, "packages", "runtime", "package.json"));
const esbuild = runtimeRequire("esbuild");
const LIMIT = 120000;
const { chromium } = createRequire(path.join(plan.repo, "package.json"))("playwright");

for (const page of plan.pages) {
  fs.mkdirSync(page.out, { recursive: true });
  const shim = page.globals.map((n) => `export const ${n} = window.${n};`).join("\n");
  await esbuild.build({
    entryPoints: [page.entry],
    bundle: true,
    write: true,
    format: "iife",
    target: "es2020",
    logLevel: "silent",
    outfile: path.join(page.out, "app.js"),
    plugins: [
      {
        name: "trimmed",
        setup(b) {
          b.onResolve({ filter: /^krate:runtime$/ }, () => ({ path: "runtime", namespace: "shim" }));
          b.onLoad({ filter: /.*/, namespace: "shim" }, () => ({ contents: shim, loader: "js" }));
          b.onResolve({ filter: /^krate:client$/ }, () => ({ path: plan.prelude }));
          b.onLoad({ filter: /\.(tsx|ts)$/ }, (args) => {
            const gen = page.modules[args.path];
            return gen ? { contents: fs.readFileSync(gen, "utf8"), loader: "js", resolveDir: path.dirname(args.path) } : undefined;
          });
        },
      },
    ],
  });
  const scripts = page.pieces.map((p) => {
    fs.copyFileSync(path.join(plan.dist, p), path.join(page.out, p));
    return `<script src="./${p}"></script>`;
  });
  fs.writeFileSync(
    path.join(page.out, "index.html"),
    `<!DOCTYPE html><html><head><meta charset="UTF-8"><title>t</title></head><body><div id="root">${page.html}</div>${scripts.join("")}<script src="./app.js"></script></body></html>`,
  );
}

const server = http.createServer((req, res) => {
  const p = path.join(plan.root, decodeURIComponent(req.url.split("?")[0]).replace(/\/$/, "/index.html"));
  fs.readFile(p, (err, body) => {
    if (err) {
      res.statusCode = 404;
      res.end();
      return;
    }
    res.setHeader("content-type", p.endsWith(".js") ? "text/javascript" : "text/html");
    res.end(body);
  });
});
await new Promise((r) => server.listen(0, "127.0.0.1", r));
const base = `http://127.0.0.1:${server.address().port}`;
const browser = await chromium.launch();
const results = {};
try {
  for (const page of plan.pages) {
    const tab = await browser.newPage();
    tab.setDefaultTimeout(LIMIT);
    const errors = [];
    tab.on("pageerror", (e) => errors.push(e.message));
    await tab.goto(`${base}/${page.name}/`);
    // The scripts are classic ones: they have run when the page has loaded.
    await tab.waitForTimeout(100);
    for (const sel of page.clicks) {
      await tab.click(sel, { timeout: LIMIT });
      await tab.waitForTimeout(50);
    }
    const text = await tab.evaluate(() => document.getElementById("root").textContent);
    results[page.name] = { text, errors };
    await tab.close();
  }
} finally {
  await browser.close();
  server.close();
}
fs.writeFileSync(plan.result, JSON.stringify(results, null, 1));
