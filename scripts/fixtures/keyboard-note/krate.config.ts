export default {
  entry: 'src/pages/index.tsx',
  pagesDir: 'src/pages',
  outDir: 'dist',
  native: {
    appId: 'org.krate.keyboardnote',
    productName: 'Krate Keyboard Note',
    version: '1.0.0',
    renderer: 'native',
    scripts: { compile: 'never' },
    window: { width: 720, height: 500 },
    permissions: ['page'],
  },
};
