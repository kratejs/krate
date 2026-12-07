// Drives the fixture built by TestBrowserThreeChunks: a @krate/three scene
// behind lazy() and behind import() mounts from its chunk, three.js and the
// engine are fetched with the chunk and not with the page script, and page
// state reaches the scene.
import http from "node:http";
import fs from "node:fs";
import path from "node:path";
import { chromium, firefox, webkit } from "playwright";

const root = process.argv[2];
const browserType = { chromium, firefox, webkit }[process.argv[3] || "chromium"];
const mime = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css" };

const requests = [];
const server = http.createServer((req, res) => {
  let p = decodeURIComponent(req.url.split("?")[0]);
  requests.push(p);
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

const until = (p, fn, arg) => p.waitForFunction(fn, arg, { timeout: 10000 });
const boxColor = () => window.__three?.scene?.getObjectByName("box")?.material.color.getHexString();
// THREE sets this global when the library is evaluated.
const threeLoaded = () => typeof window.__THREE__ !== "undefined";

async function run(name, url, fn) {
  const page = await browser.newPage({ viewport: { width: 800, height: 600 } });
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  page.on("console", (m) => {
    if (m.type() === "error") errors.push(m.text());
  });
  requests.length = 0;
  try {
    await page.goto(`${base}${url}`, { waitUntil: "load" });
    const out = await fn(page);
    if (out !== true) failures.push(`${name}: ${out}`);
    if (errors.length) failures.push(`${name}: page errors: ${errors.join(" | ")}`);
  } catch (e) {
    failures.push(`${name}: ${String(e).slice(0, 400)} (page errors: ${errors.join(" | ") || "none"}; requests: ${requests.join(" ")})`);
  }
  await page.close();
}

// The scene is mounted, sized, red, and follows the page signal without a
// new material.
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

try {
  await run("lazy() scene", "/", async (p) => {
    const html = await (await fetch(`${base}/`)).text();
    if (!html.includes("loading")) return "the Suspense fallback is not in the HTML";
    const out = await sceneFollowsState(p);
    if (out !== true) return out;
    if (await p.locator("#fallback").count()) return "the fallback is still shown";
    if (!requests.some((r) => /^\/lazy-Scene\.[a-z0-9]+\.js$/.test(r))) return `the lazy chunk was not requested: ${requests.join(" ")}`;
    return true;
  });

  await run("import() scene", "/dyn/", async (p) => {
    await until(p, () => document.querySelector("#go")?.textContent === "red");
    // Nothing of three.js is fetched or evaluated before the import.
    await p.waitForTimeout(300);
    if (await p.evaluate(threeLoaded)) return "three.js was evaluated before the chunk was imported";
    if (requests.some((r) => r.startsWith("/chunks/entry-"))) return "the chunk was fetched before the import";
    await p.click("#load");
    const out = await sceneFollowsState(p);
    if (out !== true) return out;
    if (!requests.some((r) => /^\/chunks\/entry-[a-z0-9]+\.js$/.test(r))) return `the chunk was not requested: ${requests.join(" ")}`;
    return true;
  });
} finally {
  await browser.close();
  server.close();
}

if (failures.length) {
  console.error(failures.join("\n"));
  process.exit(1);
}
console.log("three chunk checks passed");
