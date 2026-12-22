import "server-only";
import { createHash, timingSafeEqual } from "node:crypto";
import { credentials, defineAuth } from "@krate/auth";

const digest = (value: string) => createHash("sha256").update(value).digest();
const same = (a: string, b: string) => timingSafeEqual(digest(a), digest(b));

// One local account from .env, so sign-in works without a service. Without the
// two variables nobody can sign in. Replace it with your own user table, or add
// a provider such as `github` beside it (see README.md).
const localAccount = credentials({
  authorize({ email = "", password = "" }) {
    const { ADMIN_EMAIL, ADMIN_PASSWORD } = process.env;
    if (!ADMIN_EMAIL || !ADMIN_PASSWORD) return null;
    const known = same(email.trim().toLowerCase(), ADMIN_EMAIL.toLowerCase());
    if (!same(password, ADMIN_PASSWORD) || !known) return null;
    return { id: "admin", name: "Admin", email: ADMIN_EMAIL };
  },
});

export const auth = defineAuth({
  providers: [localAccount],
  session: { strategy: "jwt" },
  pages: { signIn: "/" },
  // Everything below /dashboard needs a session; src/middleware.ts applies it.
  protect: [{ source: "/dashboard" }],
});
