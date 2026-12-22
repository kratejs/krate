import { defineAuth, github } from "@krate/auth";
import { DrizzleAdapter } from "@krate/auth/drizzle";
import { db } from "./db";
import * as schema from "./db/schema/auth";

// Users and sessions live in the database. Add providers and callbacks here;
// their secrets come from the environment (AUTH_GITHUB_ID, ...).
export const auth = defineAuth({
  providers: [github],
  adapter: DrizzleAdapter(db, schema),
});
