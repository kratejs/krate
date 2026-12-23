import { createHash, randomUUID } from 'node:crypto';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { test as base, expect } from '@playwright/test';
import { buildApp, startApp } from './app-server.js';
import { runOnce } from './run-once.js';

export interface KrateAppOptions {
  dir?: string;
  build?: boolean;
  env?: Record<string, string>;
}

export interface KrateApp {
  url: string;
  output: () => string;
}

const run = (process.env.KRATE_PLAYWRIGHT_RUN ??= randomUUID());

export const test = base.extend<object, { krateOptions: KrateAppOptions; krate: KrateApp }>({
  krateOptions: [{}, { scope: 'worker', option: true }],
  krate: [
    async ({ krateOptions }, use) => {
      const dir = resolve(krateOptions.dir ?? '.');
      const env = krateOptions.env ?? {};
      if (krateOptions.build !== false) {
        const id = createHash('sha256').update(JSON.stringify([run, dir, env])).digest('hex').slice(0, 16);
        await runOnce(join(tmpdir(), `krate-playwright-${id}`), () => buildApp(dir, env));
      }
      const app = await startApp(dir, env);
      await use({ url: app.url, output: app.output });
      await app.stop();
    },
    { scope: 'worker', timeout: 600_000 },
  ],
  baseURL: async ({ krate }, use) => {
    await use(krate.url);
  },
});

export { expect };
