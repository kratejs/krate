import { defineAuth, github } from "@krate/auth";

// The session lives in an encrypted cookie. Add providers, callbacks and an
// adapter here; their secrets come from the environment (AUTH_GITHUB_ID, ...).
export const auth = defineAuth({
  providers: [github],
});
