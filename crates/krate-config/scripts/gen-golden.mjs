#!/usr/bin/env node
// Regenerates the golden output of the config fixtures from the Go CLI.
//
// Usage: node crates/krate-config/scripts/gen-golden.mjs <go-krate-binary> [case...]
//
// Each directory under tests/fixtures is a project. An optional case.json
// gives { "args": [...], "env": {...} }. The script runs
// `<go> config [args...]` with the case directory as working directory and a
// minimal environment, and writes expected.json with the exit code, stdout
// and stderr. The absolute case path is replaced by $ROOT.

import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";

const [goBin, ...only] = process.argv.slice(2);
if (!goBin) {
  console.error("usage: gen-golden.mjs <go-krate-binary> [case...]");
  process.exit(2);
}
const here = path.dirname(fileURLToPath(import.meta.url));
const fixtures = path.resolve(here, "..", "tests", "fixtures");

for (const name of fs.readdirSync(fixtures).sort()) {
  const dir = path.join(fixtures, name);
  if (!fs.statSync(dir).isDirectory() || (only.length && !only.includes(name))) continue;
  const casePath = path.join(dir, "case.json");
  const spec = fs.existsSync(casePath) ? JSON.parse(fs.readFileSync(casePath, "utf8")) : {};
  const env = { PATH: process.env.PATH, HOME: process.env.HOME, PWD: dir, ...(spec.env ?? {}) };
  const r = spawnSync(path.resolve(goBin), ["config", ...(spec.args ?? [])], {
    cwd: dir,
    env,
    encoding: "utf8",
  });
  const redact = (s) => s.split(dir).join("$ROOT");
  const expected = { code: r.status, stdout: redact(r.stdout), stderr: redact(r.stderr) };
  fs.writeFileSync(path.join(dir, "expected.json"), JSON.stringify(expected, null, 2) + "\n");
  console.log(`${name}: exit ${r.status}`);
}
