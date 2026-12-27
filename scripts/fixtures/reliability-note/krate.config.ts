import { defineConfig } from '@krate/core';

export default defineConfig({
  entry: 'src/pages/index.tsx',
  pagesDir: 'src/pages',
  outDir: 'dist',
  native: {
    appId: 'org.krate.reliability',
    productName: 'Krate Reliability Note',
    version: '1.0.0',
    renderer: 'native',
    scripts: { compile: 'never' },
    window: { width: 540, height: 300 },
    permissions: ['fs'],
  },
});
