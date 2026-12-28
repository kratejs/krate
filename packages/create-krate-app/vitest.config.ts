import { defineConfig } from 'vitest/config';

// The tests start the CLI several times each, which takes long on a busy machine.
export default defineConfig({
  // Krate answers this import itself; the dashboard's server code has it.
  resolve: { alias: { 'server-only': 'data:text/javascript,' } },
  test: { testTimeout: 60_000, hookTimeout: 60_000 },
});
