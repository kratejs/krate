import {
  existsSync,
  readFileSync,
  statSync,
} from 'node:fs';
import { basename, dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { spawnSync } from 'node:child_process';
import { planAdd, projectPackageManager } from './add.js';
import { ADDON_NAMES, applyAddons, parseAddons, type Addon, type AddonName } from './addons.js';
import { ciWorkflow } from './ci.js';
import { projectNames } from './names.js';
import { writeFiles } from './files.js';
import { setUpGit } from './git.js';
import { detectPackageManager, findUp, installEnv, type PackageManager } from './pm.js';
import { ask, askYesNo, isInteractive } from './prompt.js';
import { planTarget } from './target.js';
import { commandSpec } from './spawn.js';
import {
  DEFAULT_TEMPLATE,
  parseTemplate,
  parseTemplateAnswer,
  projectFiles,
  starterManifest,
  TEMPLATE_NAMES,
  type TemplateName,
} from './template.js';
import { krateRange } from './version.js';
import { stdin as input, stdout as output } from 'node:process';

const __dirname = dirname(fileURLToPath(import.meta.url));
const packageRoot = resolve(__dirname, '..');
const templatesRoot = join(packageRoot, 'templates');
const addonsRoot = join(packageRoot, 'addons');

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
  projectName: string;
  packageManager: PackageManager;
  skipInstall: boolean;
  git: boolean;
  template: TemplateName;
  tailwind: boolean;
  ci: boolean;
  addons: AddonName[];
  yes: boolean;
}

const HELP = `
${c.bold}create-krate-app${c.reset} - scaffold a new Krate project

${c.bold}Usage${c.reset}
  ${c.cyan}create-krate-app${c.reset} [project-directory] [options]
  ${c.cyan}create-krate-app${c.reset} add <add-on...>   Put add-ons into the Krate project in this folder

${c.bold}Options${c.reset}
  -t, --template <name>   Starter template: react (default), krate or dashboard
                          react: React idioms (useState, className); krate: signals (createSignal, class);
                          dashboard: sign-in, sidebar, charts, a table and forms, written like react
  --tailwind              Set up Tailwind CSS: a theme and base styles
  --no-tailwind           Plain CSS (the default)
  --with <add-ons>        Add-ons, separated by commas: auth, drizzle, vitest (default: none)
                          auth: sign-in with @krate/auth; drizzle: a SQLite database; vitest: tests
  --ci                    Add a GitHub Actions workflow (typecheck, build, krate check)
  -y, --yes               Ask nothing: take the default of every option not given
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

function templateValue(flag: string, value: string | undefined): TemplateName {
  const t = value === undefined ? undefined : parseTemplate(value);
  if (!t) {
    fail(
      `Invalid value for ${flag}: ${value === undefined ? '(missing)' : JSON.stringify(value)}. Use one of: ${TEMPLATE_NAMES.join(', ')}.`,
    );
  }
  return t;
}

function addonNames(value: string | undefined, flag: string): AddonName[] {
  const { names, unknown } = parseAddons(value ?? '');
  if (value === undefined || value.trim() === '' || unknown.length > 0) {
    // Tailwind is part of the compiler, not a package to add.
    const hint = unknown.includes('tailwind') ? ' Tailwind is built in: use --tailwind for a new project, or put `@import "tailwindcss";` into the global stylesheet of an existing one.' : '';
    fail(`Invalid value for ${flag}: ${unknown.length > 0 ? unknown.join(', ') : '(missing)'}. Use ${ADDON_NAMES.join(', ')} or none.${hint}`);
  }
  return names;
}

async function promptAddons(): Promise<AddonName[]> {
  for (;;) {
    const answer = await ask(`${c.bold}Add anything?${c.reset} ${ADDON_NAMES.join(', ')} (separate with commas) [none] `, input, output);
    const { names, unknown } = parseAddons(answer);
    if (unknown.length === 0) return names;
    process.stdout.write(`${c.yellow}Unknown: ${unknown.join(', ')}.${c.reset}\n`);
  }
}

async function promptTemplate(): Promise<TemplateName> {
  process.stdout.write(
    `${c.bold}Which starter?${c.reset}\n  1) React (recommended) - useState, className, onClick\n  2) Krate signals - createSignal, class\n  3) Dashboard - sign-in, sidebar, charts, table and forms\n`,
  );
  for (;;) {
    const answer = await ask(`${c.bold}Choose 1, 2 or 3${c.reset} [1] `, input, output);
    const t = parseTemplateAnswer(answer);
    if (t) return t;
    process.stdout.write(`${c.yellow}Enter 1, 2, 3, react, krate or dashboard.${c.reset}\n`);
  }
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
      case '-t':
      case '--template':
        opts.template = templateValue(arg, argv[++i]);
        break;
      case '--tailwind':
        opts.tailwind = true;
        break;
      case '--no-tailwind':
        opts.tailwind = false;
        break;
      case '--ci':
        opts.ci = true;
        break;
      case '--with':
        opts.addons = [...(opts.addons ?? []), ...addonNames(argv[++i], arg)];
        break;
      case '-y':
      case '--yes':
        opts.yes = true;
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
        if (arg.startsWith('--template=')) {
          opts.template = templateValue('--template', arg.slice('--template='.length));
          break;
        }
        if (arg.startsWith('--with=')) {
          opts.addons = [...(opts.addons ?? []), ...addonNames(arg.slice('--with='.length), '--with')];
          break;
        }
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

/** Runs the install. Returns what went wrong, or null. */
function installDependencies(pm: PackageManager, dir: string): string | null {
  process.stdout.write(
    `\n${c.bold}Installing dependencies with ${pm}...${c.reset}\n\n`,
  );
  const spec = commandSpec(pm, ['install']);
  const result = spawnSync(spec.command, spec.args, { stdio: 'inherit', cwd: dir, shell: spec.shell, env: installEnv(pm) });
  if (result.error) return `Could not run \`${pm} install\` (${result.error.message}). Everything else is done; run the install in ${dir} yourself.`;
  if (result.status !== 0) return `Dependency installation failed. Everything else is done; fix the problem above and run \`${pm} install\` in ${dir}.`;
  return null;
}

function add(parsed: ReturnType<typeof parseArgs>): void {
  const foreign = (['template', 'tailwind', 'ci', 'git', 'addons'] as const).filter((name) => parsed[name] !== undefined);
  if (foreign.length > 0) fail(`\`create-krate-app add\` takes the names of add-ons, --use-<package manager> and --skip-install only. To create a project in a folder named "add", pass ./add.`);
  const names = addonNames(parsed.positional.slice(1).join(',') || undefined, 'add');
  const dir = process.cwd();
  const packageManager = parsed.packageManager ?? projectPackageManager(dir);
  const plan = planAdd(dir, addonsRoot, names, packageManager);
  writeFiles(dir, plan.files);
  for (const rel of plan.files.keys()) process.stdout.write(`  ${c.green}${rel === 'package.json' ? 'changed' : 'created'}${c.reset} ${rel}\n`);
  if (plan.files.size === 0) process.stdout.write('Every file is there already.\n');

  const failure = plan.install && !parsed.skipInstall ? installDependencies(packageManager, dir) : null;
  if (plan.install && parsed.skipInstall) plan.todo.unshift(`Run \`${packageManager} install\`.`);
  process.stdout.write(`\n${c.bold}Left to do:${c.reset}\n${plan.todo.map((step) => `  - ${step}\n`).join('')}\n`);
  if (failure) fail(failure);
}

async function main(): Promise<void> {
  const parsed = parseArgs(process.argv.slice(2));

  if (parsed.positional.includes('__help__')) return help();
  if (parsed.positional.includes('__version__')) return version();

  if (parsed.positional[0] === 'add') return add(parsed);

  const interactive = !parsed.yes && isInteractive(input, output);

  let projectName = parsed.positional[0];
  if (!projectName) {
    // A name can also be piped in, which needs no terminal.
    if (interactive || !input.isTTY) projectName = await promptProjectName();
    if (!projectName) fail('A project name is required. Pass one as an argument, for example `create-krate-app my-project`.');
  }

  const packageManager: PackageManager =
    parsed.packageManager ?? detectPackageManager();
  const skipInstall = parsed.skipInstall ?? false;
  const git = parsed.git ?? true;

  const targetDir = resolve(process.cwd(), projectName);
  const names = projectNames(targetDir, { pkg: 'krate-app', display: 'Krate App' });

  if (existsSync(targetDir) && !statSync(targetDir).isDirectory()) {
    fail(`${targetDir} already exists and is a file. Choose a different name.`);
  }
  // Before any question, so nobody answers them for a folder that cannot be used.
  const early = planTarget(targetDir, new Map());
  if (early.problem) fail(early.problem);

  const template = parsed.template ?? (interactive ? await promptTemplate() : DEFAULT_TEMPLATE);
  const tailwind = parsed.tailwind ?? (interactive && (await askYesNo(`${c.bold}Use Tailwind CSS?${c.reset}`, input, output)));
  const wanted = parsed.addons ?? (interactive ? await promptAddons() : []);
  // The dashboard has its own sign-in.
  const addonList = template === 'dashboard' ? wanted.filter((name) => name !== 'auth') : wanted;

  process.stdout.write(
    `\n${c.bold}Creating a new Krate app in ${c.reset}${targetDir}\n\n`,
  );

  const vars = {
    __PROJECT_NAME__: names.pkg,
    __PROJECT_DISPLAY_NAME__: names.display,
    __KRATE_VERSION__: krateRange(pkg.version),
  };
  const files = projectFiles(templatesRoot, { template, packageManager, targetDir, tailwind, vars });
  const addons: Addon[] = applyAddons(files, addonsRoot, ADDON_NAMES.filter((n) => addonList.includes(n)), {
    packageManager,
    vars,
    className: template !== 'krate',
    starter: { name: template, manifest: starterManifest(templatesRoot, template) },
    inPnpmWorkspace: findUp(targetDir, 'pnpm-workspace.yaml') !== null,
  });
  if (parsed.ci) files.set('.github/workflows/ci.yml', ciWorkflow(packageManager, { test: addonList.includes('vitest') }));
  const plan = planTarget(targetDir, files);
  if (plan.problem) fail(plan.problem);
  writeFiles(targetDir, plan.files);
  if (plan.kept.length > 0) process.stdout.write(`Kept your ${plan.kept.join(', ')}.\n`);
  if (plan.merged.length > 0) process.stdout.write(`Added the missing lines to your ${plan.merged.join(', ')}.\n`);

  const failure = skipInstall ? null : installDependencies(packageManager, targetDir);
  const installed = !skipInstall && failure === null;
  const gitNote = git ? setUpGit(targetDir).note : '';

  const here = targetDir === process.cwd();
  const cdDir = here ? basename(targetDir) : projectName;
  const run = packageManager === 'npm' ? 'npm run' : `${packageManager} run`;

  process.stdout.write(`\n${failure ? '' : `${c.bold}${c.green}Success!${c.reset} `}Created ${cdDir}\n\n`);
  if (gitNote) process.stdout.write(`${c.yellow}Git:${c.reset} ${gitNote}\n\n`);
  if (parsed.ci && !existsSync(join(targetDir, '.git')) && findUp(targetDir, '.git')) {
    process.stdout.write(`${c.yellow}CI:${c.reset} GitHub runs workflows from the root of a repository only. Move .github/workflows/ci.yml there, and set \`defaults.run.working-directory\` and \`cache-dependency-path\` to this folder.\n\n`);
  }
  process.stdout.write(`${c.bold}Next steps:${c.reset}\n`);
  if (!here) process.stdout.write(`  cd ${/\s/.test(cdDir) ? JSON.stringify(cdDir) : cdDir}\n`);
  if (!installed) process.stdout.write(`  ${packageManager} install\n`);
  process.stdout.write(`  ${run} dev\n\n`);
  for (const addon of addons) {
    process.stdout.write(`${c.bold}${addon.title}${c.reset}\n${addon.next.map((step) => `  - ${step}\n`).join('')}\n`);
  }
  if (failure) fail(failure);
}

main().catch((err) => fail(err instanceof Error ? err.message : String(err)));
