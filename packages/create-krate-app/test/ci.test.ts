import { expect, test } from 'vitest';
import { ciWorkflow } from '../src/ci.js';

test('installs from the lockfile and runs the gates in order', () => {
  const steps = (text: string) => [...text.matchAll(/- run: (.+)/g)].map((m) => m[1]);
  expect(steps(ciWorkflow('npm', { test: false }))).toEqual(['npm ci', 'npm run typecheck', 'npm run build', 'npm run check -- --no-build']);
  expect(steps(ciWorkflow('pnpm', { test: true }))).toEqual([
    'pnpm install --frozen-lockfile',
    'pnpm run typecheck',
    'pnpm run test',
    'pnpm run build',
    'pnpm run check --no-build',
  ]);
  expect(steps(ciWorkflow('yarn', { test: false }))).toContain('yarn install');
  expect(ciWorkflow('bun', { test: false })).toContain('oven-sh/setup-bun@v2');
});

test('runs a pull request once', () => {
  const text = ciWorkflow('npm', { test: false });
  expect(text).toContain('  push:\n    branches: [main, master]\n  pull_request:\n');
});
