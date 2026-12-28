import { defineConfig } from 'vitest/config';

export default defineConfig({
  test: {
    // Far more than a test needs, for busy machines.
    testTimeout: 60_000,
    hookTimeout: 60_000,
    environment: 'happy-dom',
    include: ['src/**/*.test.ts', 'src/**/*.test.tsx'],
    exclude: ['src/types.test.tsx', 'src/island/types.test.tsx'],
    setupFiles: ['./vitest.setup.ts'],
  },
});
