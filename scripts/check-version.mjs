#!/usr/bin/env node
/**
 * Fails when publishable packages drift out of lockstep. Run before tagging a
 * release and in CI so a missed `set-version.mjs` is caught early.
 */
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { krateVersionsFile, renderKrateVersions } from "./gen-krate-versions.mjs";
import { nativeTemplate, nativeTemplateKrateDep, releasePackages } from "./release-packages.mjs";

const root = dirname(dirname(fileURLToPath(import.meta.url)));

const failures = [];
const packages = releasePackages.map((dir) => {
  const file = `packages/${dir}/package.json`;
  const pkg = JSON.parse(readFileSync(join(root, file), "utf8"));
  return { file, pkg };
});
const version = packages[0].pkg.version;
if (!version) failures.push(`${packages[0].file}: missing version`);

for (const { pkg } of packages) {
  if (pkg.version !== version) {
    failures.push(`${pkg.name}: ${pkg.version} != ${version}`);
  }
  if (pkg.name === "@krate/core") {
    for (const [dep, range] of Object.entries(pkg.optionalDependencies ?? {})) {
      if (dep.startsWith("@krate/core-") && range !== version) {
        failures.push(`${dep}: ${range} != ${version}`);
      }
    }
  }
  // A peer range that does not accept this version makes npm refuse to install
  // the package next to the matching @krate package (ERESOLVE).
  for (const [dep, range] of Object.entries(pkg.peerDependencies ?? {})) {
    if (dep.startsWith("@krate/") && range !== `^${version}`) {
      failures.push(`${pkg.name} peer ${dep}: ${range} != ^${version}`);
    }
  }
}

const template = readFileSync(join(root, nativeTemplate), "utf8");
const templateDeps = [...template.matchAll(nativeTemplateKrateDep)];
if (templateDeps.length === 0) failures.push(`${nativeTemplate}: no @krate dependencies found`);
for (const [, , name, range] of templateDeps) {
  if (range !== version) failures.push(`${nativeTemplate} ${name}: ${range} != ${version}`);
}

// The migrator's table of package versions is generated from the manifests.
let versionsTable = "";
try {
  versionsTable = readFileSync(join(root, krateVersionsFile), "utf8");
} catch {}
if (versionsTable !== renderKrateVersions(root)) {
  failures.push(`${krateVersionsFile}: stale; run node scripts/gen-krate-versions.mjs`);
}

// The docs site pins are updated manually and deliberately track the published
// alpha/stable train rather than the workspace version. Still require every
// @krate dependency to be an exact, consistent version.
const web = JSON.parse(readFileSync(join(root, "packages/web/package.json"), "utf8"));
const webKrate = Object.entries(web.devDependencies ?? {}).filter(([name]) => name.startsWith("@krate/") && name !== "@krate/base-docs-theme");
for (const name of ["@krate/components", "@krate/core", "@krate/runtime"]) {
  if (!web.devDependencies?.[name]) failures.push(`packages/web: missing ${name} pin`);
}
const webVersions = new Set(webKrate.map(([, range]) => range));
if (webVersions.size > 1) failures.push("packages/web: @krate dependency versions disagree");
for (const [name, range] of webKrate) {
  if (!/^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$/.test(range)) {
    failures.push(`packages/web ${name}: must be an exact version, got ${range}`);
  }
}

for (const file of [
  "packages/create-krate-app/templates/react/package.json",
  "packages/create-krate-app/templates/krate/package.json",
  "packages/create-krate-docs/templates/docs/package.json",
]) {
  const template = JSON.parse(readFileSync(join(root, file), "utf8"));
  for (const [name, range] of Object.entries(template.dependencies ?? {})) {
    if (name.startsWith("@krate/") && range !== "__KRATE_VERSION__") {
      failures.push(`${file} ${name}: expected __KRATE_VERSION__, got ${range}`);
    }
  }
}

if (failures.length) {
  console.error("check-version: publishable packages are out of sync");
  for (const failure of failures) console.error(`  ${failure}`);
  console.error("Run `node scripts/set-version.mjs <version>` before releasing.");
  process.exit(1);
}
console.log(`check-version: ${packages.length} publishable packages at ${version}`);
