// Compiled by `pnpm typecheck` with no augmentation: the session types are the
// ones @krate/auth always had.
import type { AccountTokenSource } from "../../src/accounts.js";
import type { AuthInstance } from "../../src/index.js";
import type { IssueTokenParams, JwkSet, JwksOptions, TokenClaims, TokenOptions, TokenVerifierOptions, VerifyTokenOptions } from "../../src/tokens/types.js";
import type { AuthOptions, BaseSessionUser, DefaultSession, Session, User } from "../../src/types.js";
import type { Equal, Expect } from "../helpers.js";

export type Checks = [
  Expect<Equal<Session["user"]["id"], string>>,
  Expect<Equal<Session["user"]["role"], string | null | undefined>>,
  Expect<Equal<Session["user"]["twoFactorEnabled"], boolean | undefined>>,
  Expect<Equal<Session["user"]["anything"], unknown>>,
  Expect<Equal<User["role"], string | null | undefined>>,
  Expect<Equal<DefaultSession["user"], BaseSessionUser | undefined>>,
];

export const session: Session = { user: { id: "1", name: null, plan: "pro" }, expires: "x" };
export const user: User = { email: "a@b.c", plan: "pro" };

// An Auth.js adapter (@auth/*-adapter) marks the user and account methods optional.
interface CoreAdapterUser {
  id: string;
  email: string;
  emailVerified: Date | null;
  name?: string | null;
  image?: string | null;
}
interface AuthJsStyleAdapter {
  createUser?(user: CoreAdapterUser): Promise<CoreAdapterUser> | CoreAdapterUser;
  getUser?(id: string): Promise<CoreAdapterUser | null> | CoreAdapterUser | null;
  getUserByEmail?(email: string): Promise<CoreAdapterUser | null> | CoreAdapterUser | null;
  getUserByAccount?(account: { provider: string; providerAccountId: string }): Promise<CoreAdapterUser | null> | CoreAdapterUser | null;
  updateUser?(user: Partial<CoreAdapterUser> & Pick<CoreAdapterUser, "id">): Promise<CoreAdapterUser> | CoreAdapterUser;
  linkAccount?(account: { userId: string; type: "oauth" | "oidc" | "email" | "webauthn"; provider: string; providerAccountId: string }): Promise<void> | void;
}
declare const authJsAdapter: AuthJsStyleAdapter;
export const options: AuthOptions = { adapter: authJsAdapter };

// Signed tokens: the instance methods and the programmatic-only options.
export type TokenChecks = [
  Expect<Equal<AuthInstance["issueToken"], (params?: IssueTokenParams) => Promise<string>>>,
  Expect<Equal<AuthInstance["verifyToken"], (token: string, options?: VerifyTokenOptions) => Promise<TokenClaims | null>>>,
  Expect<Equal<AuthInstance["jwks"], (options?: JwksOptions) => Promise<JwkSet>>>,
  Expect<Equal<NonNullable<TokenOptions["jwks"]>["separatePostQuantum"], boolean | undefined>>,
  Expect<Equal<AuthInstance["openAccountToken"], (account: AccountTokenSource | null | undefined, field: "access_token" | "refresh_token" | "id_token") => Promise<string | null>>>,
  Expect<Equal<TokenVerifierOptions["maxStale"], number | undefined>>,
];
export const accountOptions: AuthOptions = { accounts: { sealTokens: true, requireSealed: true } };
export const tokenOptions: AuthOptions = { tokens: { keys: "{\"keys\":[]}", audience: ["a"], maxAge: 60, jwks: { enabled: false } } };
