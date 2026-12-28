import { defineConfig } from '@krate/core';

export default defineConfig({
  entry: 'src/pages/index.tsx',
  pagesDir: 'src/pages',
  outDir: 'dist',
  native: {
    appId: 'org.krate.smokenote',
    productName: 'Krate Smoke Note',
    version: '1.0.0',
    window: { width: 520, height: 320 },
    permissions: ['app', 'fs', 'window'],
  },
});
