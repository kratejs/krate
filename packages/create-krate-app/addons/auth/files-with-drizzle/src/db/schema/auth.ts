import { createSqliteSchema } from "@krate/auth/drizzle/sqlite";

// The tables of @krate/auth, exported so drizzle-kit creates them too.
export const {
  users,
  accounts,
  sessions,
  verificationTokens,
  authenticators,
  twoFactors,
} = createSqliteSchema();
