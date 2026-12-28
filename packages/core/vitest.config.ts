import { defineConfig } from 'vitest/config';

// The tests start the CLI several times each, which takes long on a busy machine.
export default defineConfig({ test: { testTimeout: 60_000, hookTimeout: 60_000 } });
