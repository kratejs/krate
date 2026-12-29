// Post-build assertions for the docs output. Catches regressions that only show
// up in generated HTML (empty href attributes, missing social/manifest assets).
import { readFileSync, readdirSync, statSync, existsSync } from "node:fs";
import { join, relative } from "node:path";

const root = process.cwd();
const dist = join(root, "dist");

function walk(dir) {
  const out = [];
  for (const name of readdirSync(dir)) {
    const path = join(dir, name);
    const st = statSync(path);
    if (st.isDirectory()) out.push(...walk(path));
    else out.push(path);
  }
  return out;
}

const failures = [];

if (!existsSync(dist)) {
  console.error("check-output: dist/ is missing; run the build first");
  process.exit(1);
}

const htmlFiles = walk(dist).filter((f) => f.endsWith(".html"));
for (const file of htmlFiles) {
  const html = readFileSync(file, "utf8");
  if (html.includes('href=""')) {
    failures.push(`${relative(root, file)}: contains href=""`);
  }
}

for (const asset of ["site.webmanifest", "og.png"]) {
  if (!existsSync(join(dist, asset))) {
    failures.push(`dist/${asset}: missing`);
  }
}

// The docs plugin writes one ordered tree. Readers stay on their platform
// when following Previous and Next, including at both ends of the tree.
function sidebarURLs(items) {
  return items.flatMap(item => [
    ...(item.url ? [item.url] : []),
    ...sidebarURLs(item.children || []),
  ]);
}

const sidebar = JSON.parse(readFileSync(join(dist, "docs/data/sidebar.json"), "utf8"));
const urls = sidebarURLs(sidebar);
if (new Set(urls).size !== urls.length) failures.push("Duplicate docs sidebar URL");
for (const native of [false, true]) {
  const pages = urls.filter(url => url.startsWith("/docs/native/") === native);
  const home = native ? "/docs/native/" : "/docs/";
  if (pages[0] !== home) failures.push("Missing docs overview at " + home);
  for (const [i, url] of pages.entries()) {
    const html = readFileSync(join(dist, url, "index.html"), "utf8");
    const links = html.match(/<a\s[^>]*>/g) || [];
    for (const [direction, expected] of [["prev", pages[i - 1]], ["next", pages[i + 1]]]) {
      const link = links.find(tag => {
        const classes = tag.match(/\bclass=(?:"([^"]*)"|'([^']*)'|([^\s>]+))/);
        return classes?.slice(1).find(Boolean)?.split(/\s+/).includes("nav-" + direction);
      });
      const actual = link?.match(/\bhref=["']?([^"'\s>]+)/)?.[1];
      if (actual !== expected) {
        failures.push(url + " " + direction + " expected " + expected + ", got " + actual);
      }
    }
  }
}

if (failures.length > 0) {
  console.error("check-output: failed");
  for (const failure of failures) console.error("  - " + failure);
  process.exit(1);
}

console.log(`check-output: ok (${htmlFiles.length} HTML files)`);
