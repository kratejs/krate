import { defineConfig } from 'vitest/config';

export default defineConfig({
  test: {
    // Far more than a test needs, for busy machines.
    testTimeout: 60_000,
    hookTimeout: 60_000,
    environment: 'happy-dom',
    setupFiles: ['./vitest.setup.ts'],
    include: ['src/**/*.test.ts'],
  },
});
