// Build raw Markdown article downloads for the docs Page menu.
import { mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const web = fileURLToPath(new URL("../", import.meta.url));
const source = join(web, "src/content/docs");
const out = join(web, "public/reader-data");
const slug = path => path.replace(/\.mdx?$/, "").replace(/(^|\/)index$/, "") || "index";
function save(name, text) {
  const file = join(out, name);
  mkdirSync(dirname(file), { recursive: true });
  writeFileSync(file, text);
}
rmSync(out, { recursive: true, force: true });
const versions = {};
for (const file of readdirSync(source, { recursive: true }).filter(f => /\.mdx?$/.test(f))) {
  const path = file.replaceAll("\\", "/");
  const key = slug(path);
  versions[key] = { file: path };
  save("current/" + key + ".md", readFileSync(join(source, file)));
}
save("versions.json", JSON.stringify(versions));
console.log("Reader assets for", Object.keys(versions).length, "articles");
