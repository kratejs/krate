#!/usr/bin/env node
/**
 * Release-readiness gate for the v1 contract. This is intentionally stricter
 * than any individual check: it proves the version matrix is exercised, the
 * performance budgets are configured, diagnostic docs and codemods are
 * present, and the migration verification suite still exists.
 */
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";
import { gunzipSync } from "node:zlib";
import { platformManifest, platforms, programs } from "./platform-package.mjs";
import { npmPackageNames, releasePackages, trustedPublisher } from "./release-packages.mjs";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const read = (rel) => fs.readFileSync(path.join(root, rel), "utf8");
const failures = [];
const fail = (message) => failures.push(message);

const checks = read(".github/workflows/ci.yml");
// The checks and install smoke tests, then the compiler's tests.
const ci = checks + read(".github/workflows/rust-ci.yml");
const release = read(".github/workflows/release.yml");
const versionDoc = read("packages/web/src/content/docs/guides/version-matrix.md");
const webConfig = read("packages/web/krate.config.ts");
const exampleConfig = read("examples/krate.config.ts");
const matrix = JSON.parse(read("packages/web/src/data/compat-matrix.json"));

function matrixValues(key) {
  const match = ci.match(new RegExp(`${key}:\\s*\\[([^\\]]+)\\]`));
  if (!match) return [];
  return match[1].split(",").map((v) => v.trim().replace(/^["']|["']$/g, "")).filter(Boolean);
}

// 1. The version matrix page must claim only versions CI actually exercises.
const nodeVersions = matrixValues("node");
const preactVersions = matrixValues("preact");
const browsers = matrixValues("browser");
if (nodeVersions.length === 0) fail("CI has no Node version matrix");
if (preactVersions.length === 0) fail("CI has no Preact version matrix");
if (browsers.length === 0) fail("CI has no browser matrix");
const versionDocLower = versionDoc.toLowerCase();
for (const v of [...nodeVersions, ...preactVersions, ...browsers]) {
  if (!versionDocLower.includes(v.toLowerCase())) fail(`version-matrix.md does not mention CI-tested ${v}`);
}
for (const runtime of ["Node.js", "Bun", "Deno", "Chromium", "Firefox", "WebKit", "pnpm 11.9.0"]) {
  if (!versionDoc.includes(runtime)) fail(`version-matrix.md is missing ${runtime}`);
}
if (!/Go\s*\|\s*The version in `packages\/compiler\/go.mod`/.test(versionDoc)) {
  fail("version-matrix.md does not tie Go to packages/compiler/go.mod");
}

// 2. Performance budgets must be configured and enforced by CI.
for (const [label, source] of [["web", webConfig], ["examples", exampleConfig]]) {
  if (!/checks\s*:\s*\{[\s\S]*?budget\s*:\s*\{[^}]*js:[^}]*hydration:[^}]*islandJS:[^}]*route:[^}]*\}/.test(source)) {
    fail(`${label} config is missing a complete checks.budget block`);
  }
}
if (!/checks\s*:\s*\{[\s\S]*?failOn\s*:\s*["']error["']/.test(webConfig)) {
  fail("web config must fail checks on errors");
}

// 3. Every diagnostic code must be documented; the registry owns the list.
function walk(dir, out = []) {
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    if (entry.name === "node_modules" || entry.name === "dist") continue;
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) walk(full, out);
    else if (entry.name.endsWith(".go")) out.push(full);
  }
  return out;
}
const codes = new Set();
for (const file of walk(path.join(root, "packages/compiler/internal/diag"))) {
  for (const match of fs.readFileSync(file, "utf8").matchAll(/"(KR\d{4})"/g)) codes.add(match[1]);
}
if (codes.size === 0) fail("no diagnostic codes found");
const diagDoc = read("packages/web/src/content/docs/reference/diagnostics.md");
for (const code of codes) {
  if (!diagDoc.includes(`### ${code}\n`)) fail(`diagnostics reference is missing ${code}`);
}

// 4. The safe codemods and their tests/docs must remain wired.
const fixTests = read("packages/compiler/internal/fix/fix_test.go");
for (const testName of ["TestFixLowercaseEvents", "TestFixSafeDiagnosticCodemods", "TestPlanWithCodesFiltersCodemods"]) {
  if (!fixTests.includes(`func ${testName}(`)) fail(`codemod test missing: ${testName}`);
}
const safeFixesDoc = read("packages/web/src/content/docs/guides/safe-fixes.md");
for (const code of ["KR5002", "KR5005", "KR5007"]) {
  if (!safeFixesDoc.includes(code)) fail(`safe-fixes guide is missing ${code}`);
}
if (!read("packages/compiler/internal/mcp/service.go").includes('Name:        "apply_safe_fixes"')) {
  fail("MCP apply_safe_fixes tool is not registered");
}

// 5. Matrix divergences stay explicit.
for (const row of matrix.rows ?? []) {
  const label = row.id || row.area || "<unknown>";
  if ([row.source, row.islands, row.ssr].includes("partial")) {
    if (!Array.isArray(row.knownLimits) || row.knownLimits.length === 0) {
      fail(`${label}: partial surface has no documented divergence`);
    }
  }
  if (row.roadmap && [row.source, row.islands, row.ssr].includes("planned")) {
    fail(`${label}: roadmap surface is still planned`);
  }
}

// 6. Migration verification and rollback must remain part of the release gate.
if (!read("packages/compiler/internal/build/migration_verify.go").includes("func VerifyMigration(")) {
  fail("migration verification API is missing");
}
if (!read("packages/compiler/internal/build/next_migrate_verify_test.go").includes("TestNextMigrateReferenceApps")) {
  fail("three-reference-app migration verification test is missing");
}
if (!read("packages/compiler/internal/migrate/nextjs.go").includes("func Rollback(")) {
  fail("migration rollback API is missing");
}

// 7. Platform packages must not declare `bin`. They are optional dependencies
// of @krate/core; npm 10 rolls back the ones that do not match the machine and
// removes node_modules/.bin/krate, the link @krate/core created.
const coreVersion = JSON.parse(read("packages/core/package.json")).version;
for (const target of platforms) {
  if (platformManifest(target, coreVersion).bin !== undefined) {
    fail(`${target.pkg}: generated manifest declares bin (breaks node_modules/.bin/krate on npm 10)`);
  }
  const generated = path.join(root, "dist-platform", target.pkg, "package.json");
  if (fs.existsSync(generated) && JSON.parse(fs.readFileSync(generated, "utf8")).bin !== undefined) {
    fail(`dist-platform/${target.pkg}/package.json declares bin (breaks node_modules/.bin/krate on npm 10)`);
  }
}

// The compiler finds the Krate Native shells next to itself, so every generated
// package (when dist-platform/ exists) must hold all of them beside krate.
for (const target of platforms) {
  const binDir = path.join(root, "dist-platform", target.pkg, "bin");
  const exec = platformManifest(target, coreVersion).publishConfig?.executableFiles ?? [];
  for (const name of programs) {
    const file = name + target.ext;
    if (fs.existsSync(binDir) && !fs.existsSync(path.join(binDir, file))) fail(`dist-platform/${target.pkg}/bin has no ${file}`);
    if (!exec.includes(`./bin/${file}`)) fail(`${target.pkg}: ${file} is not in executableFiles`);
  }
}

// 8. The compiler must arrive executable. The mode comes from the packer, not
// from the file on disk, so this packs each package with the pnpm that publishes
// it. It runs under the repo root to pick up the pinned packageManager.
function tarMode(tgz, name) {
  const tar = gunzipSync(fs.readFileSync(tgz));
  for (let at = 0; at + 512 <= tar.length && tar[at] !== 0; ) {
    const entry = tar.toString("utf8", at, at + 100).replace(/\0.*$/, "");
    const size = parseInt(tar.toString("utf8", at + 124, at + 136), 8);
    if (entry === name) return parseInt(tar.toString("utf8", at + 100, at + 108), 8);
    at += 512 + Math.ceil(size / 512) * 512;
  }
}
const packRoot = path.join(root, "node_modules", ".cache", "krate-check-release");
for (const target of platforms.filter((t) => t.os !== "win32")) {
  const dir = path.join(packRoot, target.pkg);
  fs.rmSync(dir, { recursive: true, force: true });
  fs.mkdirSync(path.join(dir, "bin"), { recursive: true });
  for (const name of programs) fs.writeFileSync(path.join(dir, "bin", name), "binary");
  fs.writeFileSync(path.join(dir, "package.json"), JSON.stringify(platformManifest(target, coreVersion)));
  const packed = spawnSync("pnpm", ["pack"], { cwd: dir, encoding: "utf8", shell: process.platform === "win32" });
  const tgz = fs.readdirSync(dir).find((f) => f.endsWith(".tgz"));
  if (packed.status !== 0 || !tgz) {
    fail(`${target.pkg}: pnpm pack failed: ${packed.stderr || packed.stdout}`);
    continue;
  }
  for (const file of programs) {
    const mode = tarMode(path.join(dir, tgz), `package/bin/${file}`);
    if (mode === undefined || (mode & 0o111) !== 0o111) {
      fail(`${target.pkg}: bin/${file} would be published as ${mode?.toString(8)}, so every install fails with EACCES`);
    }
  }
}
fs.rmSync(packRoot, { recursive: true, force: true });

if (!ci.includes("smoke-install")) fail("CI does not run the install smoke test");
if (!release.includes("smoke-install")) fail("release workflow does not run the install smoke test");
if (!release.includes("- name: Publish to npm")) fail("release workflow has no Publish to npm step");
if (release.indexOf("smoke-install") > release.indexOf("- name: Publish to npm")) {
  fail("release workflow runs the install smoke test after publishing");
}
const smokeJob = checks.slice(checks.indexOf("  install-smoke:"));
for (const needle of ["macos-26-intel", "windows-latest", "core-darwin-x64", "core-win32-x64", "-alpine", "core-linux-x64-musl"]) {
  if (!smokeJob.includes(needle)) fail(`the CI install smoke test does not cover ${needle}`);
}
if (!ci.includes("check:release")) fail("CI does not run check:release");
if (!release.includes("check:release")) fail("release workflow does not run check:release");
// A re-run after a partial publish must skip what is already on npm, and a bad
// pre-release identifier must fail before anything is built or published.
if (!release.includes("scripts/release-plan.mjs")) fail("release workflow does not take the version and dist-tag from scripts/release-plan.mjs");
if (!/pnpm publish/.test(read("scripts/publish-packages.mjs"))) fail("scripts/publish-packages.mjs does not publish");
if (/pnpm publish\b/.test(release)) fail("release workflow publishes with pnpm publish directly; use scripts/publish-packages.mjs so a re-run skips published versions");
if (!/publish-packages\.mjs "\$DIST_TAG"/.test(release)) fail("release workflow does not publish with scripts/publish-packages.mjs");
// The tag says a release is out, so it comes after npm has every package. A tag
// that starts a release would be there for one that fails.
if (/^\s*(push|tags):/m.test(release)) fail("a tag or push must not start a release; release.yml makes the tag last");
if (!release.includes("--wait") || release.indexOf("- name: Tag the release") < release.indexOf("--wait")) fail("release workflow tags the release before npm has every package");
if (/packages\/compiler/.test(release)) fail("release workflow still handles the Go compiler, which is not released");
// A dry run publishes nothing.
for (const step of ["Publish to npm", "Wait until npm serves them", "Tag the release"]) {
  if (!release.includes(`- name: ${step}\n        if: \${{ !inputs.dry_run }}`)) fail(`release step "${step}" does not skip a dry run`);
}
for (const name of ["release-scripts", "release-page"]) {
  if (!ci.includes(`${name}.test.mjs`)) fail(`CI does not run scripts/${name}.test.mjs`);
}
// The release does not re-run the suites, so it must be gated on CI's full run
// of the commit, and publishing must wait for that gate.
if (!release.includes("scripts/release-ci-gate.mjs")) fail("release workflow is not gated on a passed CI run (scripts/release-ci-gate.mjs)");
if (!/needs:\s*\[[^\]]*\bci-gate\b[^\]]*\]/.test(release.slice(release.indexOf("  publish:")))) fail("the release publish job does not need ci-gate");
if (!ci.includes("release-ci-gate.test.mjs")) fail("CI does not run the release CI gate tests");
// The macOS packages come from another run, whose Macs can be queued again.
if (!release.includes("scripts/release-macos.mjs")) fail("release workflow does not wait for the macOS packages (scripts/release-macos.mjs)");
if (!/needs:\s*\[[^\]]*\bmacos\b[^\]]*\]/.test(release.slice(release.indexOf("  publish:")))) fail("the release publish job does not need macos");
if (!ci.includes("release-macos.test.mjs")) fail("CI does not run the macOS release tests");
// krate native build --release resolves packages/native at the compiler's
// version by the tag packages/native/v<version> (RELEASE.md, "Native module tags").
if (!release.includes("scripts/go-module-tag.mjs packages/native")) fail("release workflow does not tag the native Go module (scripts/go-module-tag.mjs packages/native)");
if (!ci.includes("go-module-tag.test.mjs")) fail("CI does not run the Go module tag tests");

// 9. Every package that is not private is released, by one list. A package left
// out of it was never versioned or published (@krate/app), or shipped a peer
// range its own release did not satisfy (@krate/three, @krate/konva).
const listed = new Set(releasePackages);
for (const entry of fs.readdirSync(path.join(root, "packages"), { withFileTypes: true })) {
  const manifest = path.join(root, "packages", entry.name, "package.json");
  if (!entry.isDirectory() || !fs.existsSync(manifest)) continue;
  const pkg = JSON.parse(fs.readFileSync(manifest, "utf8"));
  if (!pkg.private && !listed.has(entry.name)) fail(`packages/${entry.name} (${pkg.name}) is not private but is not in scripts/release-packages.mjs`);
  if (pkg.private && listed.has(entry.name)) fail(`packages/${entry.name} (${pkg.name}) is private but is in scripts/release-packages.mjs`);
}
// publish-packages.mjs and the release page read the same list.
const names = npmPackageNames();
if (new Set(names).size !== names.length) fail("scripts/release-packages.mjs lists a package twice");
if (names.at(-1) !== "@krate/core") fail("@krate/core must be the last package of scripts/release-packages.mjs");
if (!read("scripts/smoke-install.mjs").includes("releasePackages")) fail("the install smoke test does not install every released package");

// 10. Trusted publishing: npm only accepts the OIDC token of the workflow each
// package trusts, provenance requires repository.url to name the same
// repository, and a package that is not on npm yet must stop the release
// before it builds or publishes anything.
if (!fs.existsSync(path.join(root, ".github", "workflows", trustedPublisher.workflow))) {
  fail(`scripts/release-packages.mjs trusts .github/workflows/${trustedPublisher.workflow}, which does not exist`);
}
if (!/^\s*id-token:\s*write\s*$/m.test(release)) fail("release workflow does not grant id-token: write, so npm trusted publishing cannot authenticate");
const registered = release.indexOf("publish-packages.mjs --check-registered");
if (registered === -1) fail("release workflow does not check that every package is on npm (publish-packages.mjs --check-registered)");
else if (registered > release.indexOf("./.github/actions/platform-package")) fail("release workflow checks that every package is on npm only after it starts building");
const repoURL = (u) => (u ?? "").replace(/^git\+/, "").replace(/\.git$/, "").replace(/^https:\/\/github\.com\//, "");
for (const dir of releasePackages) {
  const pkg = JSON.parse(read(`packages/${dir}/package.json`));
  if (repoURL(pkg.repository?.url) !== trustedPublisher.repository) fail(`${pkg.name}: repository.url ${pkg.repository?.url} does not name ${trustedPublisher.repository}, so provenance from trusted publishing is rejected`);
}
for (const target of platforms) {
  const pkg = platformManifest(target, "0.0.0");
  if (repoURL(pkg.repository?.url) !== trustedPublisher.repository) fail(`${pkg.name}: repository.url does not name ${trustedPublisher.repository}`);
}

if (failures.length > 0) {
  console.error("check-release: the v1 release contract is not satisfied");
  for (const message of failures) console.error(`  ${message}`);
  process.exit(1);
}
console.log(`check-release: ok (${nodeVersions.length} Node, ${preactVersions.length} Preact, ${browsers.length} browser versions; ${codes.size} diagnostics)`);
