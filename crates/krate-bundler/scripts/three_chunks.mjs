// Drives the three-chunks fixture (crates/krate-bundler/tests/three_browser.rs):
// a @krate/three scene behind lazy() and behind import() mounts from its
// chunk, three.js is not loaded with the page script, and page state reaches
// the scene without recreating its material.
//
// Usage: node three_chunks.mjs <dist> [chromium]
import http from "node:http";
import fs from "node:fs";
import path from "node:path";
import { createRequire } from "node:module";
import { LIMIT, live, patient } from "./live.mjs";

const require = createRequire(import.meta.url);
const pw = require("playwright");
const root = process.argv[2];
const browserType = pw[process.argv[3] || "chromium"];
const mime = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css" };
const server = http.createServer((req, res) => {
  let p = decodeURIComponent(req.url.split("?")[0]);
  if (p.endsWith("/")) p += "index.html";
  else if (!path.extname(p)) p += "/index.html";
  fs.readFile(path.join(root, p), (err, body) => {
    if (err) {
      res.statusCode = 404;
      res.end("not found");
      return;
    }
    res.setHeader("content-type", mime[path.extname(p)] || "application/octet-stream");
    res.end(body);
  });
});
await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
const base = `http://127.0.0.1:${server.address().port}`;
const browser = await browserType.launch({ headless: true, args: ["--use-angle=swiftshader", "--enable-unsafe-swiftshader"] });
const failures = [];
const until = (p, fn) => p.waitForFunction(fn, undefined, { timeout: LIMIT });
const boxColor = () => window.__three?.scene?.getObjectByName("box")?.material.color.getHexString();

async function sceneFollowsState(p) {
  await until(p, boxColor);
  if ((await p.evaluate(boxColor)) !== "ff0000") return `initial color ${await p.evaluate(boxColor)}`;
  await until(p, () => window.__three.gl.info.render.triangles > 0);
  const width = await p.evaluate(() => document.querySelector("#scene canvas").getBoundingClientRect().width);
  if (width !== 400) return `canvas width ${width}`;
  const material = await p.evaluate(() => window.__three.scene.getObjectByName("box").material.uuid);
  await p.click("#go");
  await until(p, () => window.__three.scene.getObjectByName("box").material.color.getHexString() === "0000ff");
  if ((await p.evaluate(() => window.__three.scene.getObjectByName("box").material.uuid)) !== material) {
    return "a prop change recreated the material";
  }
  if ((await p.textContent("#go")) !== "blue") return "the page binding did not update";
  return true;
}

async function run(name, url, fn) {
  const page = patient(await browser.newPage({ viewport: { width: 800, height: 600 } }));
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  page.on("console", (m) => {
    if (m.type() === "error") errors.push(m.text());
  });
  try {
    await page.goto(`${base}${url}`, { waitUntil: "load" });
    await live(page);
    const out = await fn(page);
    if (out !== true) failures.push(`${name}: ${out}`);
  } catch (e) {
    failures.push(`${name}: ${String(e).split("\n")[0]}`);
  }
  if (errors.length) failures.push(`${name}: page errors: ${errors.join(" | ")}`);
  await page.close();
}

await run("lazy() scene", "/", async (p) => {
  const out = await sceneFollowsState(p);
  if (out !== true) return out;
  if (await p.locator("#fallback").count()) return "the fallback is still shown";
  return true;
});
await run("import() scene", "/dyn/", async (p) => {
  await p.waitForTimeout(200);
  if (await p.evaluate(() => typeof window.__THREE__ !== "undefined")) return "three.js loaded with the page";
  await p.click("#load");
  return sceneFollowsState(p);
});
await browser.close();
server.close();
if (failures.length) {
  console.error(failures.join("\n"));
  process.exit(1);
}
console.log("three chunk checks passed");
