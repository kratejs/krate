import "server-only";
import { createClient } from "@libsql/client";
import { drizzle } from "drizzle-orm/libsql";

// For API routes, server actions and pages rendered on the server. The
// "server-only" import fails the build when browser code reaches this file.
export const db = drizzle(
  createClient({
    url: process.env.DATABASE_URL ?? "file:local.db",
    authToken: process.env.DATABASE_AUTH_TOKEN,
  }),
);
