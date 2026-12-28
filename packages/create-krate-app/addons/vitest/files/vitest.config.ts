import { fileURLToPath } from "node:url";
import { defineConfig } from "vitest/config";

export default defineConfig({
  resolve: {
    alias: {
      "@": fileURLToPath(new URL("./src", import.meta.url)),
      // Krate answers this import itself; it marks a module that must not
      // reach the browser. Tests run in Node, where it means nothing.
      "server-only": "data:text/javascript,",
    },
  },
  test: { include: ["src/**/*.test.{ts,tsx}"] },
});
