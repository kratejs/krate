import { defineConfig } from '@krate/core';

export default defineConfig({
  entry: 'src/pages/index.tsx',
  pagesDir: 'src/pages',
  outDir: 'dist',
  native: {
    appId: 'org.krate.pilotnote',
    productName: 'Pilot Note',
    version: '1.1.0',
    permissions: ['app', 'fs', 'window', 'updater'],
    window: { width: 520, height: 320 },
    updater: {
      url: 'https://updates.invalid/{channel}/latest-{target}.json',
      publicKey: 'TEST_PUBLIC_KEY',
      channel: 'beta',
      maxStarts: 1,
      healthTimeout: 60,
      confirm: 'app',
    },
  },
});
