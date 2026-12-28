#!/usr/bin/env node
// Audit the transfer archives from the platform-package action and the pnpm archives
// they would ship as. With package names at the end, audit only those targets.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import {
  appendFileSync, createReadStream, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, statSync, symlinkSync, writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { linkProblems } from './platform-links.mjs';
import { dataNotice, packageNotice, platformManifest, platforms, programs } from './platform-package.mjs';

const [inputPath, outputPath, version, ...names] = process.argv.slice(2);
assert.ok(inputPath && outputPath && version, 'Usage: native-sprint-package-audit.mjs <transfer-dir> <evidence-dir> <version> [package...]');
const selected = names.length ? platforms.filter(({ pkg }) => names.includes(pkg)) : platforms;
assert.ok(!names.length || selected.length === names.length, 'Package names must be known and unique');
const input = resolve(inputPath);
const output = resolve(outputPath);
const tarballs = join(output, 'tarballs');
const root = resolve(process.env.KRATE_AUDIT_SOURCE || join(import.meta.dirname, '..'));
const work = mkdtempSync(join(tmpdir(), 'krate-package-audit-'));
const scope = join(work, 'node_modules', '@krate');
const result = { version, auditCommit: process.env.GITHUB_SHA || null,
  sourceCommit: process.env.KRATE_AUDIT_SOURCE_COMMIT || null,
  runner: `${process.platform}/${process.arch}`, packages: [] };

function command(program, args, options = {}) {
  const opts = { encoding: 'utf8', maxBuffer: 8 << 20, timeout: 180_000, ...options };
  return execFileSync(program, args, opts);
}

const text = (file) => readFileSync(file, 'utf8');
const json = (file) => JSON.parse(text(file));
const log = (name, contents) => appendFileSync(join(output, name), contents);
const zip = (name) => join(input, `${name}.tgz`);
async function sha256(path) {
  const hash = createHash('sha256');
  for await (const chunk of createReadStream(path)) hash.update(chunk);
  return hash.digest('hex');
}

function unpack(archive, base, binNames, where, npm) {
  const listing = command('tar', ['-tzf', archive]).trim().split('\n');
  const prefix = base + '/';
  const allowed = ['LICENSE', 'NOTICE', 'README.md', 'package.json', ...binNames.map((file) => `bin/${file}`)].sort();
  const files = listing.filter((entry) => entry !== prefix && entry !== prefix + 'bin/');
  assert.deepEqual(files.sort(), allowed.map((entry) => prefix + entry), `archive contents for ${archive}`);
  const details = command('tar', ['-tvzf', archive]);
  log('tar-contents.log', `${archive}\n${details}\n`);
  const records = details.trim().split('\n').map((line) => ({
    mode: line.slice(0, 10), name: line.split(/\s+/).at(-1),
  }));
  for (const { mode, name } of records) {
    const directory = name === prefix || name === prefix + 'bin/';
    assert.equal(mode[0], directory ? 'd' : '-', `${archive} ${name} type`);
    if (name.startsWith(prefix + 'bin/') && !directory && (npm || !name.endsWith('.exe'))) {
      assert.match(mode, /^-..x..x..x$/, `${archive} ${name} executable bits`);
    }
  }
  mkdirSync(where, { recursive: true });
  const args = ['-xzf', archive, '-C', where];
  if (npm) args.push('--strip-components=1');
  command('tar', args);
}

function auditLinks(file, target, program) {
  const id = command('file', ['-b', file]).trim();
  const architecture = target.cpu === 'arm64' ? /(?:ARM aarch64|arm64|Aarch64)/i : /(?:x86-64|x86_64)/i;
  const format = { win32: /^PE32\+ executable/, darwin: /^Mach-O 64-bit (?:[a-zA-Z0-9_-]+ )?executable\b/, linux: /^ELF 64-bit/ };
  assert.match(id, architecture, `${target.pkg}/${program} architecture`);
  assert.match(id, format[target.os], `${target.pkg}/${program} binary format`);

  let links;
  if (target.os === 'linux') {
    links = command('readelf', ['-W', '-V', '-l', '-d', file]);
    if (target.musl) {
      assert.doesNotMatch(links, /GLIBC_|ld-linux-|NEEDED.*libc\.so\.6/, `${target.pkg}/${program} glibc dependency`);
    } else {
      assert.match(links, /interpreter: \/[^\]]*ld-linux-/, `${target.pkg}/${program} glibc loader`);
    }
  } else if (target.os === 'win32') {
    links = command('llvm-objdump', ['--private-headers', file]);
    assert.match(links, /DLL Name:/, `${target.pkg}/${program} PE import table`);
  } else {
    const args = ['--macho', '--dylibs-used', file];
    links = process.platform === 'darwin' ? command('xcrun', ['llvm-objdump', ...args]) : command('llvm-objdump', args);
    const dylibs = links.split('\n').map((line) => /^\s+(\S+) \(compatibility version/.exec(line)?.[1]).filter(Boolean);
    assert.ok(dylibs.length, `${target.pkg}/${program} Mach-O dylibs`);
    for (const lib of dylibs) {
      assert.match(lib, /^\/(?:System\/Library|usr\/lib)\//, `${target.pkg}/${program} non-system Mach-O dylib`);
    }
  }
  log('binary-links.log', `${target.pkg}/bin/${program}\n${id}\n${links}\n`);
  assert.deepEqual(linkProblems(file, target, { shell: program !== 'krate' + target.ext }), [],
    `${target.pkg}/${program} release link policy`);
  return id;
}

async function auditTarballs(target, record) {
  const { pkg, ext } = target;
  const source = join(work, 'transfer');
  const binNames = programs.map((name) => name + ext);
  unpack(zip(pkg), pkg, binNames, source, false);
  record.transferSha256 = await sha256(zip(pkg));
  const transferred = join(source, pkg);
  const pkgFiles = join(scope, pkg);
  const name = `krate-${pkg}-${version}.tgz`;
  const archive = join(tarballs, name);
  const info = command('pnpm', ['pack', '--pack-destination', tarballs], { cwd: transferred });
  console.log(info.trim());
  record.npmTarball = name;
  record.npmSha256 = await sha256(archive);
  record.npmBytes = statSync(archive).size;
  unpack(archive, 'package', binNames, pkgFiles, true);

  const expected = platformManifest(target, version);
  const actual = json(join(pkgFiles, 'package.json'));
  assert.deepEqual(actual, expected, `${pkg} npm manifest`);
  // The original Windows dry run checked out the root documents with
  // CRLF. The generated package preamble always uses LF. Match the exact
  // two documents for that checkout and reject changes during packing.
  const license = text(join(root, 'LICENSE'));
  const upstream = text(join(root, 'NOTICE'));
  const crlf = target.os === 'win32' && text(join(transferred, 'LICENSE')).includes('\r\n');
  const checkout = source => crlf ? source.replaceAll('\n', '\r\n') : source;
  const expectedDocs = {
    LICENSE: checkout(license),
    NOTICE: packageNotice(`@krate/${pkg}`) + dataNotice(checkout(upstream)),
  };
  for (const [file, contents] of Object.entries(expectedDocs)) {
    assert.equal(text(join(transferred, file)), contents, `${pkg} transferred ${file}`);
    assert.equal(text(join(pkgFiles, file)), contents, `${pkg} packed ${file}`);
  }
  record.checkoutLineEndings = crlf ? 'CRLF' : 'LF';
  record.notice = true;
  record.executables = {};
  for (const name of programs) {
    const file = name + ext;
    const installed = join(pkgFiles, 'bin', file);
    const hash = await sha256(installed);
    assert.equal(hash, await sha256(join(transferred, 'bin', file)), `${pkg}/${file} changed during pnpm pack`);
    assert.equal(statSync(installed).mode & 0o111, 0o111, `${pkg}/${file} extracted executable bits`);
    const format = auditLinks(installed, target, file);
    record.executables[file] = { sha256: hash, format };
  }
  assert.equal(new Set(Object.values(record.executables).map(({ sha256 }) => sha256)).size, programs.length,
    `${pkg} has duplicate executable payloads`);
  rmSync(transferred, { recursive: true, force: true });
}

const cases = [
  { shell: 'krate-shell-lean' },
  { shell: 'krate-shell-ts', typescript: true },
  { shell: 'krate-shell-db', sqlite: true },
  { shell: 'krate-shell', typescript: true, sqlite: true },
  { shell: 'krate-shell-native', native: true },
];

function makeFixture(path, { typescript, sqlite }) {
  mkdirSync(join(path, 'pages'), { recursive: true });
  writeFileSync(join(path, 'krate.config.ts'), `export default {
  entry: 'pages/index.tsx', pagesDir: 'pages',
  native: { appId: 'org.krate.packageaudit', productName: 'Package Audit', permissions: ${sqlite ? "['kv']" : '[]'} },
};\n`);
  if (typescript) writeFileSync(join(path, 'pages', 'say.host.ts'), 'export function hello() { return "host audit"; }\n');
  const code = [
    ...(typescript ? ['import { hello } from "./say.host";'] : []),
    ...(sqlite ? ['import { get } from "@krate/app/kv";'] : []),
    'export default function Page() {',
    '  return <main>Package audit',
    ...(typescript ? ['    <button onClick={async () => console.log(await hello())}>Host</button>'] : []),
    ...(sqlite ? ['    <button onClick={async () => console.log(await get("audit"))}>Database</button>'] : []),
    '  </main>;',
    '}',
  ];
  writeFileSync(join(path, 'pages', 'index.tsx'), code.join('\n') + '\n');
}

async function auditShells(target, record) {
  const host = selected.find((item) => item.os === process.platform && item.cpu === process.arch && !item.musl);
  const driver = target.musl || (target.os === process.platform && target.cpu === process.arch) ? target : host;
  assert.ok(driver, `include a package that runs on ${process.platform}/${process.arch} to audit shell selection`);
  const first = join(scope, driver.pkg, 'bin', 'krate' + driver.ext);
  const same = target === driver;
  const triplet = `${target.os === 'win32' ? 'windows' : target.os}/${target.cpu === 'x64' ? 'amd64' : 'arm64'}`;
  const env = Object.fromEntries(Object.entries(process.env).filter(([key]) => !key.startsWith('KRATE_SHELL')));
  delete env.KRATE_NATIVE_RENDERER;
  delete env.KRATE_NATIVE_WINDOW;
  env.KRATE_NO_UPDATE_NOTIFIER = '1';
  env.npm_config_registry = 'http://127.0.0.1:1';
  const cli = command(first, ['--version'], { env }).trim();
  assert.ok(cli.includes(version), `${driver.pkg} compiler version: ${cli}`);
  record.shellSelection = { compiler: driver.pkg, mode: same ? 'adjacent' : 'cross-target', cases: [] };
  for (const choice of cases) {
    const path = join(work, 'apps', target.pkg, choice.shell);
    makeFixture(path, choice);
    const out = join(path, 'release');
    const shell = join(scope, target.pkg, 'bin', choice.shell + target.ext);
    const args = ['native', 'build', path, '--release', '--target', triplet, '--out', out,
      ...(choice.native ? ['--renderer', 'native', '--window', 'cpu'] : [])];
    const run = () => {
      try {
        const logText = command(first, args, { cwd: path, env });
        log('shell-selection.log', `${target.pkg} ${args.join(' ')}\n${logText}\n`);
      } catch (error) {
        log('shell-selection.log', `${target.pkg} ${args.join(' ')}\n${error.stdout || ''}\n${error.stderr || ''}\n`);
        throw error;
      }
    };
    run();
    const report = json(join(out, 'report.json'));
    assert.equal(report.hostJs, Boolean(choice.typescript), `${target.pkg}/${choice.shell} host JS fixture`);
    assert.equal(report.areas.linked.includes('kv'), Boolean(choice.sqlite), `${target.pkg}/${choice.shell} SQLite fixture`);
    assert.deepEqual(report.targets.map(({ target }) => target), [triplet]);
    const executable = join(out, report.targets[0].binary);
    const automatic = await sha256(executable);
    args.push('--shell', shell);
    run();
    assert.equal(await sha256(executable), automatic, `${target.pkg} auto-selected a shell other than ${choice.shell}`);
    record.shellSelection.cases.push({ shell: choice.shell, releaseSha256: automatic });
    rmSync(path, { recursive: true, force: true });
  }
}

function writeReport() {
  const table = result.packages.map((pkg) =>
    `| ${pkg.name} | ${pkg.npmSha256 || 'Pending'} | ${pkg.status} |`).join('\n');
  writeFileSync(join(output, 'summary.md'), `# Native platform package rehearsal

Version \`${version}\` · Runner \`${result.runner}\`

| Package | pnpm tarball SHA-256 | Audit |
| --- | --- | --- |
${table}

The archive transfers, npm archives, binary link checks and shell selections are recorded in the attached audit files.
`);
  writeFileSync(join(output, 'audit.json'), JSON.stringify(result, null, 2) + '\n');
  writeFileSync(join(output, 'SHA256SUMS'), result.packages.filter((pkg) => pkg.npmSha256)
    .map((pkg) => `${pkg.npmSha256}  tarballs/${pkg.npmTarball}\n`).join(''));
}

mkdirSync(tarballs, { recursive: true });
try {
  mkdirSync(scope, { recursive: true });
  for (const name of ['runtime', 'app']) symlinkSync(join(root, 'packages', name), join(scope, name), 'dir');
  if (!names.length) {
    assert.deepEqual(readdirSync(input).filter((file) => file.endsWith('.tgz')).sort(),
      selected.map(({ pkg }) => `${pkg}.tgz`).sort(), 'platform transfer archive set');
  }
  for (const target of selected) {
    const record = { name: target.pkg, status: 'Pending' };
    result.packages.push(record);
    try {
      await auditTarballs(target, record);
      record.status = 'Packed';
    } catch (error) {
      record.status = 'Failed';
      record.error = error.message;
      console.error(`${target.pkg}: ${error.stack}`);
    }
  }
  for (const target of selected) {
    const record = result.packages.find(({ name }) => name === target.pkg);
    if (record.status !== 'Packed') continue;
    try {
      await auditShells(target, record);
      record.status = 'Passed';
      console.log(`${target.pkg}: verified ${record.npmSha256}`);
    } catch (error) {
      record.status = 'Failed';
      record.error = error.message;
      console.error(`${target.pkg}: ${error.stack}`);
    }
  }
  if (!result.packages.every(({ status }) => status === 'Passed')) process.exitCode = 1;
} finally {
  writeReport();
  rmSync(work, { recursive: true, force: true });
}
