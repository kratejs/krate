#!/usr/bin/env node
import {
  existsSync,
  readFileSync,
  statSync,
} from 'node:fs';
import { basename, dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { spawnSync } from 'node:child_process';
import { projectNames } from './names.js';
import { addYarnFiles, renderTemplates, writeFiles } from './files.js';
import { setUpGit } from './git.js';
import { detectPackageManager, installEnv, type PackageManager } from './pm.js';
import { ask, isInteractive } from './prompt.js';
import { planTarget } from './target.js';
import { commandSpec } from './spawn.js';
import { krateRange } from './version.js';
import { stdin as input, stdout as output } from 'node:process';

const __dirname = dirname(fileURLToPath(import.meta.url));
const packageRoot = resolve(__dirname, '..');
const templatesRoot = join(packageRoot, 'templates');

const pkg = JSON.parse(readFileSync(join(packageRoot, 'package.json'), 'utf-8')) as {
  name: string;
  version: string;
};

const c = {
  reset: '\x1B[0m',
  bold: '\x1B[1m',
  dim: '\x1B[2m',
  red: '\x1B[31m',
  green: '\x1B[32m',
  yellow: '\x1B[33m',
  cyan: '\x1B[36m',
};

interface Options {
  packageManager: PackageManager;
  skipInstall: boolean;
  git: boolean;
}

const HELP = `
${c.bold}create-krate-docs${c.reset} - scaffold a new Krate documentation site

${c.bold}Usage${c.reset}
  ${c.cyan}create-krate-docs${c.reset} [project-directory] [options]

${c.bold}Options${c.reset}
  --use-npm               Install dependencies with npm
  --use-pnpm              Install dependencies with pnpm
  --use-yarn              Install dependencies with yarn
  --use-bun               Install dependencies with bun
  --skip-install          Skip dependency installation
  --no-git                Do not create a git repository (never done inside an existing one)
  -h, --help              Show this help message
  -v, --version           Show the CLI version
`;

function help(): void {
  process.stdout.write(HELP);
}

function version(): void {
  process.stdout.write(`${pkg.version}\n`);
}

function fail(message: string): never {
  process.stderr.write(`${c.red}Error:${c.reset} ${message}\n`);
  process.exit(1);
}

function parseArgs(argv: string[]): Partial<Options> & { positional: string[] } {
  const opts: Partial<Options> & { positional: string[] } = { positional: [] };
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    switch (arg) {
      case '--use-npm':
        opts.packageManager = 'npm';
        break;
      case '--use-pnpm':
        opts.packageManager = 'pnpm';
        break;
      case '--use-yarn':
        opts.packageManager = 'yarn';
        break;
      case '--use-bun':
        opts.packageManager = 'bun';
        break;
      case '--skip-install':
      case '--no-install':
        opts.skipInstall = true;
        break;
      case '--git':
        opts.git = true;
        break;
      case '--no-git':
        opts.git = false;
        break;
      case '-h':
      case '--help':
        opts.positional.push('__help__');
        break;
      case '-v':
      case '--version':
        opts.positional.push('__version__');
        break;
      default:
        if (arg.startsWith('-')) {
          fail(`Unknown option: ${arg}`);
        }
        opts.positional.push(arg);
        break;
    }
  }
  return opts;
}

function promptProjectName(): Promise<string> {
  return ask(`${c.bold}What is your project named?${c.reset} `, input, output);
}

function installDependencies(pm: PackageManager, dir: string): void {
  process.stdout.write(
    `\n${c.bold}Installing dependencies with ${pm}...${c.reset}\n\n`,
  );
  const spec = commandSpec(pm, ['install']);
  const result = spawnSync(spec.command, spec.args, { stdio: 'inherit', cwd: dir, shell: spec.shell, env: installEnv(pm) });
  if (result.error) {
    fail(`Could not run \`${pm} install\` (${result.error.message}). The project was created in ${dir}; run the install there yourself.`);
  }
  if (result.status !== 0) {
    fail(`Dependency installation failed. The project was created in ${dir}; fix the problem above and run \`${pm} install\` there.`);
  }
}

async function main(): Promise<void> {
  const parsed = parseArgs(process.argv.slice(2));

  if (parsed.positional.includes('__help__')) return help();
  if (parsed.positional.includes('__version__')) return version();

  let projectName = parsed.positional[0];
  if (!projectName) {
    // A name can also be piped in, which needs no terminal.
    if (isInteractive(input, output) || !input.isTTY) projectName = await promptProjectName();
    if (!projectName) fail('A project name is required. Pass one as an argument, for example `create-krate-docs my-project`.');
  }

  const packageManager: PackageManager =
    parsed.packageManager ?? detectPackageManager();
  const skipInstall = parsed.skipInstall ?? false;
  const git = parsed.git ?? true;

  const targetDir = resolve(process.cwd(), projectName);
  const names = projectNames(targetDir, { pkg: 'krate-docs', display: 'My Docs' });

  if (existsSync(targetDir) && !statSync(targetDir).isDirectory()) {
    fail(`${targetDir} already exists and is a file. Choose a different name.`);
  }
  // Before any question, so nobody answers them for a folder that cannot be used.
  const early = planTarget(targetDir, new Map());
  if (early.problem) fail(early.problem);

  process.stdout.write(
    `\n${c.bold}Creating a new Krate docs site in ${c.reset}${targetDir}\n\n`,
  );

  const files = renderTemplates([join(templatesRoot, 'docs')], {
    __PROJECT_NAME__: names.pkg,
    __PROJECT_DISPLAY_NAME__: names.display,
    __KRATE_VERSION__: krateRange(pkg.version),
  }, packageManager);
  if (packageManager === 'yarn') addYarnFiles(files, targetDir);
  const plan = planTarget(targetDir, files);
  if (plan.problem) fail(plan.problem);
  writeFiles(targetDir, plan.files);
  if (plan.kept.length > 0) process.stdout.write(`Kept your ${plan.kept.join(', ')}.\n`);
  if (plan.merged.length > 0) process.stdout.write(`Added the missing lines to your ${plan.merged.join(', ')}.\n`);

  const installed = !skipInstall;
  if (installed) installDependencies(packageManager, targetDir);
  const gitNote = git ? setUpGit(targetDir).note : '';

  const here = targetDir === process.cwd();
  const cdDir = here ? basename(targetDir) : projectName;
  const run = packageManager === 'npm' ? 'npm run' : `${packageManager} run`;

  process.stdout.write(`\n${c.bold}${c.green}Success!${c.reset} Created ${cdDir}\n\n`);
  if (gitNote) process.stdout.write(`${c.yellow}Git:${c.reset} ${gitNote}\n\n`);
  process.stdout.write(`${c.bold}Next steps:${c.reset}\n`);
  if (!here) process.stdout.write(`  cd ${/\s/.test(cdDir) ? JSON.stringify(cdDir) : cdDir}\n`);
  if (!installed) process.stdout.write(`  ${packageManager} install\n`);
  process.stdout.write(`  ${run} dev\n\n`);
}

main().catch((err) => fail(err instanceof Error ? err.message : String(err)));
