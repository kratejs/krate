import { defineConfig } from "vitest/config";

export default defineConfig({
  test: {
    environment: "node",
    include: ["src/**/*.test.ts"],
    // Far more than a test needs, for busy machines.
    testTimeout: 60_000,
    hookTimeout: 60_000,
  },
});
