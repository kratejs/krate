#!/usr/bin/env node
// Compares `krate config` of the Go CLI with `krate-rs config` of the Rust
// CLI: exit code, stdout and stderr for each project, plus `config --schema`.
//
// Usage: node scripts/rust-config-parity.mjs <go-bin> <rust-bin> [--redact] [dirs...]
//
// Without dirs it checks every directory in the repository that has a
// tracked krate.config.* file. --redact hides values in the printed diffs
// (key paths and line numbers only), for private projects.

import { spawnSync } from "node:child_process";
import path from "node:path";
import process from "node:process";

const argv = process.argv.slice(2);
const redact = argv.includes("--redact");
const positional = argv.filter((a) => a !== "--redact");
if (positional.length < 2) {
  console.error("usage: rust-config-parity.mjs <go-bin> <rust-bin> [--redact] [dirs...]");
  process.exit(2);
}
const [goBin, rustBin, ...dirArgs] = positional;

function repoProjects() {
  const top = spawnSync("git", ["rev-parse", "--show-toplevel"], { encoding: "utf8" });
  if (top.status !== 0) {
    console.error("not in a git checkout; pass project directories");
    process.exit(2);
  }
  const root = top.stdout.trim();
  const files = spawnSync("git", ["ls-files"], { cwd: root, encoding: "utf8", maxBuffer: 1 << 28 });
  const dirs = new Set();
  for (const f of files.stdout.split("\n")) {
    if (/(^|\/)krate\.config\.(ts|js|mjs|json)$/.test(f)) {
      dirs.add(path.join(root, path.dirname(f)));
    }
  }
  return [...dirs].sort();
}

function run(bin, args) {
  const r = spawnSync(bin, args, {
    cwd: process.cwd(),
    env: process.env,
    encoding: "utf8",
    maxBuffer: 1 << 28,
  });
  if (r.error) {
    return { status: -1, stdout: "", stderr: String(r.error) };
  }
  return { status: r.status, stdout: r.stdout, stderr: r.stderr };
}

function flatten(value, prefix, out) {
  if (Array.isArray(value)) {
    if (value.length === 0) out.set(prefix || "$", "[]");
    value.forEach((v, i) => flatten(v, `${prefix}[${i}]`, out));
  } else if (value && typeof value === "object") {
    const keys = Object.keys(value);
    if (keys.length === 0) out.set(prefix || "$", "{}");
    for (const k of keys) flatten(value[k], prefix ? `${prefix}.${k}` : k, out);
  } else {
    out.set(prefix || "$", JSON.stringify(value));
  }
  return out;
}

function parseJSON(text) {
  try {
    return { ok: true, value: JSON.parse(text) };
  } catch {
    return { ok: false };
  }
}

const show = (v) => (redact ? "<redacted>" : v);

// Key paths that differ between two JSON documents, plus key order changes.
function jsonDiff(a, b) {
  const fa = flatten(a, "", new Map());
  const fb = flatten(b, "", new Map());
  const lines = [];
  const keys = new Set([...fa.keys(), ...fb.keys()]);
  for (const k of [...keys].sort()) {
    const va = fa.get(k);
    const vb = fb.get(k);
    if (va === vb) continue;
    if (va === undefined) lines.push(`  + ${k}: ${show(vb)} (rust only)`);
    else if (vb === undefined) lines.push(`  - ${k}: ${show(va)} (go only)`);
    else lines.push(`  ~ ${k}: go ${show(va)} rust ${show(vb)}`);
  }
  return lines;
}

function lineDiff(label, a, b) {
  const la = a.split("\n");
  const lb = b.split("\n");
  const out = [];
  const n = Math.max(la.length, lb.length);
  for (let i = 0; i < n; i++) {
    if (la[i] === lb[i]) continue;
    if (redact) {
      out.push(`  ${label} line ${i + 1} differs`);
    } else {
      out.push(`  ${label} line ${i + 1}:`);
      out.push(`    go:   ${JSON.stringify(la[i] ?? null)}`);
      out.push(`    rust: ${JSON.stringify(lb[i] ?? null)}`);
    }
  }
  return out;
}

function compare(name, args) {
  const g = run(goBin, args);
  const r = run(rustBin, args);
  const problems = [];
  let keyPaths = 0;
  if (g.status !== r.status) problems.push(`  exit code: go ${g.status} rust ${r.status}`);
  if (g.stdout !== r.stdout) {
    const ja = parseJSON(g.stdout);
    const jb = parseJSON(r.stdout);
    if (ja.ok && jb.ok) {
      const d = jsonDiff(ja.value, jb.value);
      keyPaths = d.length;
      if (d.length === 0) problems.push("  stdout: same JSON, different bytes (key order or formatting)");
      else problems.push("  stdout JSON differs:", ...d);
    } else {
      problems.push(...lineDiff("stdout", g.stdout, r.stdout));
    }
  }
  if (g.stderr !== r.stderr) problems.push(...lineDiff("stderr", g.stderr, r.stderr));
  const ok = problems.length === 0;
  const extra = !ok && redact ? ` (${keyPaths} differing key paths)` : "";
  console.log(`${ok ? "PASS" : "FAIL"} ${name}${extra}`);
  if (!ok) console.log(problems.join("\n"));
  return ok;
}

const dirs = dirArgs.length > 0 ? dirArgs : repoProjects();
let failed = 0;
if (!compare("config --schema", ["config", "--schema"])) failed++;
for (const dir of dirs) {
  const label = redact ? `${path.basename(path.resolve(dir))} (redacted)` : dir;
  if (!compare(label, ["config", dir])) failed++;
}
console.log(`\n${dirs.length + 1 - failed}/${dirs.length + 1} matched`);
process.exit(failed > 0 ? 1 : 0);
