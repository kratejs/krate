import { defineConfig } from '@krate/core';

export default defineConfig({
  entry: 'src/pages/index.tsx',
  pagesDir: 'src/pages',
  outDir: 'dist',
  native: {
    appId: 'com.example.bench',
    productName: 'Native Bench',
    version: '1.0.0',
    window: { width: 1280, height: 800, resizable: true },
  },
});
