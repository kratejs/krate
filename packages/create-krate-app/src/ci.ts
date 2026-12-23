import type { PackageManager } from './pm.js';

function setupSteps(pm: PackageManager): string[] {
  const node = (cache: string) => [
    '      - uses: actions/setup-node@v4',
    '        with:',
    '          node-version: lts/*',
    ...(cache ? [`          cache: ${cache}`] : []),
  ];
  switch (pm) {
    case 'pnpm':
      return ['      - uses: pnpm/action-setup@v4', '        with:', '          version: 11', ...node('pnpm'), '      - run: pnpm install --frozen-lockfile'];
    case 'yarn':
      return [...node(''), '      - run: npm install -g --force corepack && corepack enable', '      - run: yarn install'];
    case 'bun':
      return [...node(''), '      - uses: oven-sh/setup-bun@v2', '      - run: bun install --frozen-lockfile'];
    default:
      return [...node('npm'), '      - run: npm ci'];
  }
}

export function ciWorkflow(pm: PackageManager, options: { test: boolean }): string {
  return [
    'name: CI',
    '',
    'on:',
    '  push:',
    // A pull request runs once, for itself and not for the push to its branch too.
    '    branches: [main, master]',
    '  pull_request:',
    '',
    'permissions:',
    '  contents: read',
    '',
    'jobs:',
    '  ci:',
    '    runs-on: ubuntu-latest',
    '    steps:',
    '      - uses: actions/checkout@v4',
    ...setupSteps(pm),
    `      - run: ${pm} run typecheck`,
    ...(options.test ? [`      - run: ${pm} run test`] : []),
    `      - run: ${pm} run build`,
    `      - run: ${pm} run check${pm === 'npm' ? ' --' : ''} --no-build`,
    '',
  ].join('\n');
}
