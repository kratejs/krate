#!/usr/bin/env node
/**
 * Builds the per-platform binary packages (@krate/core-<platform>) that
 * @krate/core depends on. Each holds the compiler (bin/krate) and the four
 * shells of Krate Native (bin/krate-shell and its smaller variants) side by
 * side, and on macOS the one with the native renderer; the compiler looks for
 * the shells next to itself.
 *
 * These packages are intentionally NOT committed to git and live OUTSIDE the
 * pnpm workspace (in dist-platform/) so they don't affect the lockfile. They
 * are generated on demand by this script and published to npm during a release.
 *
 * Usage:
 *   node scripts/build-platform-packages.mjs [package...]
 *
 * Without a package it builds the one of this machine and copies its programs
 * to packages/core/bin, where a source checkout finds them. A package of
 * another platform needs that platform's Rust target and a linker for it:
 * macOS builds both macOS packages, Windows both Windows packages.
 *
 * Environment:
 *   KRATE_ONLY_PLATFORM=core-linux-x64   The same as naming that package
 *   KRATE_BUILD_PROFILE=dev              Unoptimized programs, for install checks
 */

import { spawnSync } from 'node:child_process';
import { chmodSync, copyFileSync, cpSync, existsSync, mkdirSync, readFileSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { delimiter, dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { nativeShell, packageNotice, platformManifest, platforms, programsOf, shells } from './platform-package.mjs';
import { linkProblems } from './platform-links.mjs';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const kratePkgDir = join(root, 'packages', 'core');
const outBase = join(root, 'dist-platform');
const targetDir = resolve(root, process.env.CARGO_TARGET_DIR || 'target');
const dev = process.env.KRATE_BUILD_PROFILE === 'dev';
const version = JSON.parse(readFileSync(join(kratePkgDir, 'package.json'), 'utf-8')).version;

function fail(message) {
  console.error(`build-platform-packages: ${message}`);
  process.exit(1);
}

function run(command, args, env = process.env) {
  const res = spawnSync(command, args, { cwd: root, stdio: 'inherit', env });
  if (res.error) fail(`${command}: ${res.error.message}`);
  if (res.status !== 0) process.exit(res.status ?? 1);
}

function onPath(name) {
  return (process.env.PATH ?? '').split(delimiter).some((dir) => dir && existsSync(join(dir, name)));
}

/** The environment of cargo for one program of a package. */
function cargoEnv(target, shell) {
  const env = { ...process.env };
  const key = target.rust.toUpperCase().replaceAll('-', '_');
  const flags = [];
  // Without this the programs need the Visual C++ redistributable, which a
  // fresh Windows does not have.
  if (target.os === 'win32') flags.push('-C', 'target-feature=+crt-static');
  if (target.musl) {
    if (onPath('musl-gcc')) {
      env[`CC_${target.rust.replaceAll('-', '_')}`] = 'musl-gcc';
      env[`CARGO_TARGET_${key}_LINKER`] = 'musl-gcc';
    }
    if (shell) {
      // A static program cannot load the webview at run time. A dynamic one
      // asks for libgcc_s, which a glibc machine has only for glibc, so the
      // unwinder that Rust ships for musl takes its place.
      const sysroot = spawnSync('rustc', ['--print', 'sysroot'], { cwd: root, encoding: 'utf8' }).stdout.trim();
      const unwinder = join(sysroot, 'lib', 'rustlib', target.rust, 'lib', 'self-contained', 'libunwind.a');
      if (!existsSync(unwinder)) fail(`${unwinder} does not exist; run rustup target add ${target.rust}`);
      const dir = join(targetDir, 'musl-unwinder');
      mkdirSync(dir, { recursive: true });
      copyFileSync(unwinder, join(dir, 'libgcc_s.a'));
      flags.push('-C', 'target-feature=-crt-static', '-L', `native=${dir}`);
    }
  }
  // Flags of the target only, so build scripts and macros stay as they are.
  if (flags.length > 0) env[`CARGO_TARGET_${key}_RUSTFLAGS`] = flags.join(' ');
  return env;
}

function build(target, name, crate, profile, more, env) {
  const args = ['build', '--target', target.rust, '-p', crate, ...more];
  if (!dev) args.push('--profile', profile);
  run('cargo', args, env);
  const built = join(targetDir, target.rust, dev ? 'debug' : profile, (crate === 'krate-cli' ? 'krate-rs' : crate === nativeShell.crate ? nativeShell.name : crate) + target.ext);
  const file = join(outBase, target.pkg, 'bin', name + target.ext);
  copyFileSync(built, file);
  if (process.platform !== 'win32') chmodSync(file, 0o755);
  const problems = linkProblems(file, target, { shell: name !== 'krate' });
  if (problems.length > 0) fail(`${target.pkg}: ${problems.join('; ')}`);
  console.log(`    ${name + target.ext}: ${(statSync(file).size / 1048576).toFixed(1)} MiB`);
}

function writePackage(target) {
  const dir = join(outBase, target.pkg);
  writeFileSync(join(dir, 'package.json'), JSON.stringify(platformManifest(target, version), null, 2) + '\n');
  cpSync(join(root, 'LICENSE'), join(dir, 'LICENSE'));
  writeFileSync(join(dir, 'NOTICE'), packageNotice(`@krate/${target.pkg}`));
  writeFileSync(
    join(dir, 'README.md'),
    `# @krate/${target.pkg}\n\nPlatform binaries for \`@krate/core\`: \`krate\` and the shells of Krate Native (\`${programsOf(target).slice(1).join('`, `')}\`). Generated by \`scripts/build-platform-packages.mjs\` - do not edit.\n`,
  );
}

const asked = process.argv.slice(2);
if (asked.length === 0 && process.env.KRATE_ONLY_PLATFORM) asked.push(process.env.KRATE_ONLY_PLATFORM);
for (const name of asked) if (!platforms.some((t) => t.pkg === name)) fail(`no package ${name}; there are ${platforms.map((t) => t.pkg).join(', ')}`);
const musl = process.platform === 'linux' && !process.report?.getReport().header.glibcVersionRuntime;
const here = (t) => t.os === process.platform && t.cpu === process.arch && !!t.musl === musl;
const chosen = platforms.filter((t) => (asked.length > 0 ? asked.includes(t.pkg) : here(t)));
if (chosen.length === 0) fail(`no package for ${process.platform}-${process.arch}`);

console.log(`Generating platform packages (version ${version})...`);
run(process.execPath, [join(root, 'scripts', 'sync-krate-docs.mjs')]);
for (const target of chosen) {
  const dir = join(outBase, target.pkg);
  rmSync(dir, { recursive: true, force: true });
  mkdirSync(join(dir, 'bin'), { recursive: true });
  console.log(`  Building ${target.pkg} (${target.rust})...`);
  build(target, 'krate', 'krate-cli', 'release', [], cargoEnv(target, false));
  for (const { name, features } of shells) {
    build(target, name, 'krate-shell', 'shell', ['--no-default-features', '--features', features.join(',')], cargoEnv(target, true));
  }
  if (programsOf(target).includes(nativeShell.name)) build(target, nativeShell.name, nativeShell.crate, 'shell', [], cargoEnv(target, true));
  writePackage(target);
  console.log(`    -> ${dir}`);
}
if (asked.length === 0) {
  const [target] = chosen;
  mkdirSync(join(kratePkgDir, 'bin'), { recursive: true });
  for (const name of programsOf(target)) cpSync(join(outBase, target.pkg, 'bin', name + target.ext), join(kratePkgDir, 'bin', name + target.ext));
  console.log('Local dev binaries -> packages/core/bin');
}
console.log('Done. Platform packages generated under dist-platform/ (gitignored).');
