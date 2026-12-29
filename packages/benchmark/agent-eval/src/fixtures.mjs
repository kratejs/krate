// Builds the two starting apps once, into <work>/templates/{krate,next}. Every
// run copies one of them fresh.
//
//   node src/fixtures.mjs [--force]
//
// Krate: scaffolded by this checkout's create-krate-app (react template), with
// @krate/{core,runtime,components} symlinked to the checkout's built packages.
// `npx --no krate` in the scaffold's .mcp.json resolves, through
// node_modules/.bin/krate and packages/core/bin/krate.js, to the Rust binary in
// packages/core/bin/krate, which is a source build and so wins over any
// platform package. Build it first (README).
//
// Next: create-next-app at a pinned version, App Router, TypeScript, no
// Tailwind, with the AGENTS.md and bundled docs it generates. Its MCP server
// (next-devtools-mcp) is installed as a devDependency and wired up for both
// agents, so each framework gets its own official agent setup.
import fs from 'node:fs';
import path from 'node:path';
import { evalRoot, repoRoot, run, sh, workDir, writeFiles } from './util.mjs';

export const NEXT_VERSION = '16.5.1';
export const NEXT_DEVTOOLS_MCP_VERSION = '0.4.2';

export function templatesDir() {
  return path.join(workDir(), 'templates');
}

function log(msg) {
  process.stdout.write(`[fixtures] ${msg}\n`);
}

async function must(cmd, args, opts) {
  const r = await run(cmd, args, { timeoutMs: 900000, ...opts });
  if (!r.ok) throw new Error(`${cmd} ${args.join(' ')} failed (${r.code})\n${r.stdout}\n${r.stderr}`);
  return r;
}

export async function buildKrateTemplate({ force = false } = {}) {
  const dest = path.join(templatesDir(), 'krate');
  if (fs.existsSync(dest) && !force) return dest;
  fs.rmSync(dest, { recursive: true, force: true });
  fs.mkdirSync(templatesDir(), { recursive: true });
  const cli = path.join(repoRoot, 'packages/create-krate-app/dist/index.js');
  if (!fs.existsSync(cli)) throw new Error('build create-krate-app first: pnpm --filter create-krate-app run build');
  const bin = path.join(repoRoot, 'packages/core/bin/krate');
  if (!fs.existsSync(bin)) throw new Error('build the compiler first: cargo build --release -p krate-cli && cp target/release/krate-rs packages/core/bin/krate');
  const scratch = path.join(templatesDir(), '_scaffold');
  fs.rmSync(scratch, { recursive: true, force: true });
  fs.mkdirSync(scratch, { recursive: true });
  await must('node', [cli, 'acme-site', '--template', 'react', '--skip-install', '--no-git'], { cwd: scratch });
  fs.renameSync(path.join(scratch, 'acme-site'), dest);
  fs.rmSync(scratch, { recursive: true, force: true });

  // Install only the third-party dev dependencies (types, typescript); the
  // @krate packages are linked from this checkout.
  const pkgPath = path.join(dest, 'package.json');
  const pkg = JSON.parse(fs.readFileSync(pkgPath, 'utf8'));
  const full = JSON.stringify(pkg, null, 2) + '\n';
  const thirdParty = { name: pkg.name, version: pkg.version, private: true, type: 'module', devDependencies: { '@types/node': pkg.devDependencies['@types/node'], '@types/react': pkg.devDependencies['@types/react'], typescript: pkg.devDependencies.typescript } };
  fs.writeFileSync(pkgPath, JSON.stringify(thirdParty, null, 2) + '\n');
  await must('npm', ['install', '--no-audit', '--no-fund', '--no-package-lock'], { cwd: dest });
  fs.writeFileSync(pkgPath, full);
  fs.rmSync(path.join(dest, 'package-lock.json'), { force: true });
  fs.mkdirSync(path.join(dest, 'node_modules/@krate'), { recursive: true });
  for (const p of ['core', 'runtime', 'components']) {
    fs.symlinkSync(path.join(repoRoot, 'packages', p), path.join(dest, 'node_modules/@krate', p));
  }
  fs.mkdirSync(path.join(dest, 'node_modules/.bin'), { recursive: true });
  fs.symlinkSync('../@krate/core/bin/krate.js', path.join(dest, 'node_modules/.bin/krate'));

  // Codex reads .codex/config.toml in trusted projects; the Krate command
  // writes the same server entry the scaffold's .mcp.json has for Claude Code.
  const inst = sh(bin, ['mcp', 'install', dest, '--client', 'codex', '--allow-tasks', 'typecheck']);
  if (!inst.ok) throw new Error(`krate mcp install --client codex failed\n${inst.out}`);
  gitBaseline(dest);
  return dest;
}

export async function buildNextTemplate({ force = false } = {}) {
  const dest = path.join(templatesDir(), 'next');
  if (fs.existsSync(dest) && !force) return dest;
  fs.rmSync(dest, { recursive: true, force: true });
  fs.mkdirSync(templatesDir(), { recursive: true });
  const scratch = path.join(templatesDir(), '_scaffold');
  fs.rmSync(scratch, { recursive: true, force: true });
  fs.mkdirSync(scratch, { recursive: true });
  await must(
    'npx',
    ['--yes', `create-next-app@${NEXT_VERSION}`, 'acme-site', '--ts', '--app', '--no-tailwind', '--no-eslint', '--src-dir', '--import-alias', '@/*', '--use-npm', '--agents-md', '--no-agent-feedback', '--disable-git', '--yes'],
    { cwd: scratch },
  );
  fs.renameSync(path.join(scratch, 'acme-site'), dest);
  fs.rmSync(scratch, { recursive: true, force: true });
  fs.rmSync(path.join(dest, '.next'), { recursive: true, force: true });

  // Same pages, content and styling as the Krate app.
  fs.rmSync(path.join(dest, 'src/app'), { recursive: true, force: true });
  fs.cpSync(path.join(evalRoot, 'fixtures/next/overlay/src'), path.join(dest, 'src'), { recursive: true });
  const kt = path.join(templatesDir(), 'krate');
  fs.copyFileSync(path.join(kt, 'src/styles/global.css'), path.join(dest, 'src/app/globals.css'));
  fs.copyFileSync(path.join(kt, 'src/components/Counter.module.css'), path.join(dest, 'src/components/Counter.module.css'));
  fs.cpSync(path.join(kt, 'public'), path.join(dest, 'public'), { recursive: true });
  fs.rmSync(path.join(dest, 'public/robots.txt'), { force: true });

  // Next's own agent tooling: the MCP server, installed locally and pinned.
  await must('npm', ['install', '--save-dev', '--no-audit', '--no-fund', `next-devtools-mcp@${NEXT_DEVTOOLS_MCP_VERSION}`], { cwd: dest });
  writeFiles(dest, {
    '.mcp.json': JSON.stringify({ mcpServers: { 'next-devtools': { command: 'npx', args: ['--no', 'next-devtools-mcp'] } } }, null, 2) + '\n',
    '.codex/config.toml': '[mcp_servers.next-devtools]\ncommand = "npx"\nargs = ["--no", "next-devtools-mcp"]\n',
  });
  // Claude Code in this repo's CLAUDE.md convention: AGENTS.md is the guide.
  fs.writeFileSync(path.join(dest, 'CLAUDE.md'), '@AGENTS.md\n');
  gitBaseline(dest);
  return dest;
}

function gitBaseline(dir) {
  if (!fs.existsSync(path.join(dir, '.gitignore'))) fs.writeFileSync(path.join(dir, '.gitignore'), 'node_modules\n.next\ndist\n.krate\n');
  const g = (...a) => sh('git', a, { cwd: dir, env: { ...process.env, GIT_AUTHOR_NAME: 'eval', GIT_AUTHOR_EMAIL: 'eval@example.invalid', GIT_COMMITTER_NAME: 'eval', GIT_COMMITTER_EMAIL: 'eval@example.invalid' } });
  g('init', '-q', '-b', 'main');
  g('add', '-A');
  g('commit', '-q', '-m', 'baseline');
}

export function versions() {
  const read = (p) => { try { return JSON.parse(fs.readFileSync(p, 'utf8')); } catch { return {}; } };
  const bin = path.join(repoRoot, 'packages/core/bin/krate');
  const next = read(path.join(templatesDir(), 'next/node_modules/next/package.json')).version;
  return {
    krate: (sh(bin, ['version']).out || '').trim(),
    krateCore: read(path.join(repoRoot, 'packages/core/package.json')).version,
    next,
    react: read(path.join(templatesDir(), 'next/node_modules/react/package.json')).version,
    nextDevtoolsMcp: read(path.join(templatesDir(), 'next/node_modules/next-devtools-mcp/package.json')).version,
    claude: (sh('claude', ['--version']).out || '').trim(),
    codex: (sh('codex', ['--version']).out || '').trim(),
    node: process.version,
    gitSha: (sh('git', ['rev-parse', 'HEAD'], { cwd: repoRoot }).out || '').trim(),
  };
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const force = process.argv.includes('--force');
  log(`work dir ${workDir()}`);
  log('building the Krate template');
  await buildKrateTemplate({ force });
  log('building the Next.js template');
  await buildNextTemplate({ force });
  log(JSON.stringify(versions()));
}
