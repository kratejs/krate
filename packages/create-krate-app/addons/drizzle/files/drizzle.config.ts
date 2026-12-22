import { defineConfig } from "drizzle-kit";

// drizzle-kit runs outside Krate, so it has to read .env itself.
try {
  process.loadEnvFile();
} catch {
  // No .env: the variables come from the shell, or the default applies.
}

export default defineConfig({
  dialect: "turso",
  schema: "./src/db/schema/*.ts",
  out: "./drizzle",
  dbCredentials: {
    url: process.env.DATABASE_URL ?? "file:local.db",
    authToken: process.env.DATABASE_AUTH_TOKEN,
  },
});
