#!/usr/bin/env node
/**
 * Builds the per-platform binary packages (@krate/core-<platform>) that
 * @krate/core depends on. Each holds the compiler (bin/krate), four
 * webview shells and krate-shell-native side by
 * side; the compiler looks for the shells next to itself.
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
 *   KRATE_SHELL_PROFILE=train            Optimizes the native shell for what it does with pages: it is built
 *                                        with counters, shown pages in windows (this needs a display and
 *                                        `rustup component add llvm-tools`) and built again. A package that
 *                                        does not run on this machine is built without.
 *   KRATE_SHELL_PROFILE=<file.profdata>  The same with a profile that is there already
 */

import { spawnSync } from 'node:child_process';
import { chmodSync, copyFileSync, cpSync, existsSync, mkdirSync, readFileSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { delimiter, dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { dataNotice, nativeShell, packageNotice, platformManifest, platforms, programs, shells } from './platform-package.mjs';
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

/** The names of programs that differ from those of their crates. */
const bins = { 'krate-cli': 'krate-rs', 'krate-native-shell': nativeShell };

/** The environment with one more flag for the compiler of the target. */
function withFlag(env, target, flag) {
  const key = `CARGO_TARGET_${target.rust.toUpperCase().replaceAll('-', '_')}_RUSTFLAGS`;
  return { ...env, [key]: [env[key], flag].filter(Boolean).join(' ') };
}

/** The environment that builds the native shell for what a training run did. */
function profiled(target) {
  const env = cargoEnv(target, true);
  const wanted = process.env.KRATE_SHELL_PROFILE;
  if (!wanted || dev) return env;
  let profile = resolve(root, wanted);
  if (wanted === 'train') {
    if (!here(target)) {
      console.log(`    ${nativeShell}: ${target.pkg} does not run here, so it is built without a profile`);
      return env;
    }
    profile = join(targetDir, `${target.rust}.profdata`);
    // The counters are there before the crates are optimized together, which
    // only takes time and memory here.
    const counting = { ...withFlag(env, target, '-Cprofile-generate'), CARGO_PROFILE_SHELL_LTO: 'off' };
    run('cargo', ['build', '--target', target.rust, '-p', 'krate-native-shell', '--profile', 'shell'], counting);
    const shell = join(targetDir, target.rust, 'shell', nativeShell + target.ext);
    run(process.execPath, [join(root, 'scripts', 'native-shell-profile.mjs'), shell, profile]);
  }
  if (!existsSync(profile)) fail(`KRATE_SHELL_PROFILE: ${profile} does not exist`);
  // Cargo splits these flags at spaces.
  if (/\s/.test(profile)) fail(`KRATE_SHELL_PROFILE: ${profile} has a space in it; set CARGO_TARGET_DIR to a path without one`);
  return withFlag(env, target, `-Cprofile-use=${profile}`);
}

function build(target, name, crate, profile, more, env) {
  const args = ['build', '--target', target.rust, '-p', crate, ...more];
  if (!dev) args.push('--profile', profile);
  run('cargo', args, env);
  const built = join(targetDir, target.rust, dev ? 'debug' : profile, (bins[crate] ?? crate) + target.ext);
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
  // The program has the locale data in it, whose license is in the root's NOTICE.
  writeFileSync(join(dir, 'NOTICE'), packageNotice(`@krate/${target.pkg}`) + dataNotice(readFileSync(join(root, 'NOTICE'), 'utf8')));
  writeFileSync(
    join(dir, 'README.md'),
    `# @krate/${target.pkg}\n\nThe [Krate](https://krate.js.org) programs for one platform: \`krate\`, and the shells of its desktop apps (\`${programs.slice(1).join('`, `')}\`).\n\nDo not install this yourself. [\`@krate/core\`](https://www.npmjs.com/package/@krate/core) picks the package of your machine.\n`,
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
  build(target, nativeShell, 'krate-native-shell', 'shell', [], profiled(target));
  writePackage(target);
  console.log(`    -> ${dir}`);
}
if (asked.length === 0) {
  const [target] = chosen;
  mkdirSync(join(kratePkgDir, 'bin'), { recursive: true });
  for (const name of programs) cpSync(join(outBase, target.pkg, 'bin', name + target.ext), join(kratePkgDir, 'bin', name + target.ext));
  console.log('Local dev binaries -> packages/core/bin');
}
console.log('Done. Platform packages generated under dist-platform/ (gitignored).');
