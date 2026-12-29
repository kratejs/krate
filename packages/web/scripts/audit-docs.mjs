// Source checks run in CI before a site build. --html checks generated IDs too.
import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import ts from "typescript";

const web = fileURLToPath(new URL("../", import.meta.url));
const read = file => readFileSync(join(web, file), "utf8");
const root = "src/content/docs";
const files = readdirSync(join(web, root), {recursive:true}).filter(f => /\.mdx?$/.test(f));
const failures = [];
let examples = 0;
const corpus = files.map(file => {
  const text = read(join(root,file));
  // Partial snippets, deliberately broken examples and config fragments
  // aren't complete modules. Compile every standalone TSX page.
  for (const match of text.matchAll(/^```(tsx|jsx)[^\n]*\n([\s\S]*?)^```/gm)) {
    const code = match[2];
    if (!/^export default function\b/m.test(code)) continue;
    const result = ts.transpileModule(code, {
      fileName:"example.tsx", reportDiagnostics:true,
      compilerOptions:{target:ts.ScriptTarget.ES2022, module:ts.ModuleKind.ESNext, jsx:ts.JsxEmit.ReactJSX},
    });
    examples++;
    for (const error of result.diagnostics) failures.push(file + ": " + ts.flattenDiagnosticMessageText(error.messageText, "\n"));
  }
  return text;
}).join("\n");

function checkNames(label, names, content) {
  const missing = names.filter(name => !new RegExp("\\b"+name+"\\b").test(content));
  console.log(label, names.length, "checked.", missing.length, "missing:", missing.join(", "));
  if (missing.length) failures.push(label + ": " + missing.join(", "));
}
const usage = read("../../crates/krate-cli/src/help.rs").split("Commands:")[1].split("Flags:")[0];
checkNames("CLI commands", Array.from(usage.matchAll(/^ {2}([\w:]+)\s/gm),m=>m[1]),read(root+"/cli.md"));
const help = read("../../crates/krate-cli/src/help.rs");
const flags = new Set(help.match(/--[a-z][-a-z0-9]*/g));
const documented = new Set(read(root+"/cli.md").match(/--[a-z][-a-z0-9]*/g));
for (const flag of flags) if (!documented.has(flag)) failures.push("Missing CLI flag " + flag);
console.log(flags.size, "CLI flags checked");
for (const [slug, example] of Object.entries(JSON.parse(read("public/reader-examples.json")))) {
  if (!read(root+"/"+slug+".md").replaceAll("\r","").includes(example.source)) failures.push("Refresh "+slug+" with node scripts/compile-reader.mjs");
}
const parse = file => ts.createSourceFile(file,read(file),ts.ScriptTarget.Latest,true);
const config = parse("../core/src/config.ts").statements.find(n=>ts.isInterfaceDeclaration(n)&&n.name.text==="KrateConfig");
checkNames("Config keys", config.members.filter(ts.isPropertySignature).map(n=>n.name.text), read(root+"/reference/config.md"));
const runtime = parse("../runtime/src/index.ts").statements
  .filter(n=>ts.isExportDeclaration(n)&&!n.isTypeOnly&&n.exportClause&&ts.isNamedExports(n.exportClause))
  .flatMap(n=>n.exportClause.elements.filter(e=>!e.isTypeOnly).map(e=>e.name.text));
checkNames("Runtime value exports", runtime, corpus);
console.log(files.length,"articles,",examples,"TSX modules transpiled");
if (!examples) failures.push("No examples found");
if (process.argv.includes("--html")) {
  const pages = new Map();
  for (const f of readdirSync(join(web,"dist/docs"),{recursive:true}).filter(f=>f.endsWith("index.html"))) {
    const url="/docs/"+f.replaceAll("\\","/").slice(0,-10);
    const text=read(join("dist/docs",f));
    const ids=new Set(Array.from(text.matchAll(/\sid=["']?([^"'\s>]+)/g),m=>m[1]));
    const links=Array.from(text.matchAll(/<a\b[^>]*?\shref=["']?([^"'\s>]+)/g),m=>m[1]);
    pages.set(url,{ids,links});
  }
  for (const [url,{links}] of pages) for (const href of new Set(links)) {
    if (!href.startsWith("/docs/") && !href.startsWith("#")) continue;
    const target=new URL(href,"https://local"+url);
    const path=target.pathname.replace(/\/?$/,"/");
    if (/\.[\w]+$/.test(target.pathname)) continue;
    const id=decodeURIComponent(target.hash.slice(1));
    if (!pages.has(path) || (id&&!pages.get(path).ids.has(id))) failures.push(url+" -> "+href);
  }
  console.log(pages.size,"rendered pages checked");
}
if (failures.length) {
  console.error([...new Set(failures)].join("\n"));
  process.exitCode=1;
}
