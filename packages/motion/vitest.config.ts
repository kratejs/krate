import { defineConfig } from 'vitest/config';

export default defineConfig({
  test: {
    environment: 'happy-dom',
    include: ['src/**/*.test.ts', 'src/**/*.test.tsx'],
    exclude: ['src/types.test.tsx', 'src/island/types.test.tsx'],
    setupFiles: ['./vitest.setup.ts'],
  },
});
