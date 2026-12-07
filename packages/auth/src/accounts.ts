import { secretList, sealString, unsealString, type Secret } from "./crypto.js";
import type { CryptoSuite } from "./crypto/types.js";
import { AuthError } from "./errors.js";
import { checkKemKey, openSealedStringWith, sealToWith, type KemPrivateKey, type KemPublicKey } from "./seal-core.js";
import type { Account } from "./types.js";

export type AccountTokenField = "access_token" | "refresh_token" | "id_token";

export interface AccountOptions {
  /** true seals with AUTH_SECRET (AES-256-GCM). A KemPublicKey seals to that public key, so this app can write tokens it cannot read back. */
  sealTokens?: boolean | KemPublicKey;
  /** Lets openAccountToken read values sealed to the public key above. Leave unset on a web tier that should be write-only. */
  unsealKey?: KemPrivateKey;
  /**
   * true makes openAccountToken return null for a value that is not sealed, instead of passing
   * plain text through. Turn it on once existing rows have been re-sealed or re-linked.
   */
  requireSealed?: boolean;
}

/** An adapter account row: the identity plus the token columns. */
export type AccountTokenSource = Pick<Account, "provider" | "providerAccountId" | AccountTokenField>;

export interface AccountSealer {
  /** A copy of the account with its token fields sealed; the account itself when sealing is off. */
  seal(account: Account): Promise<Account>;
  /** Opens `account[field]`, checking it was sealed for this provider account and field. */
  open(account: AccountTokenSource | null | undefined, field: AccountTokenField): Promise<string | null>;
}

const FIELDS: readonly AccountTokenField[] = ["access_token", "refresh_token", "id_token"];

function bad(message: string): AuthError {
  return new AuthError("Configuration", `accounts.${message}`, 500);
}

function validate(suite: CryptoSuite, key: unknown, name: string): void {
  if (key === null || typeof key !== "object") throw bad(`${name} must be an object with \`alg\` and a base64url key`);
  try {
    checkKemKey(suite, key as KemPublicKey & KemPrivateKey, name === "sealTokens" ? "publicKey" : "privateKey");
  } catch (err) {
    if (err instanceof AuthError) throw new AuthError(err.code, `accounts.${name}: ${err.message}`, err.status);
    throw err;
  }
}

/** Binds a sealed value to its provider account and column. JSON keeps the parts unambiguous. */
const binding = (account: AccountTokenSource, field: AccountTokenField) => JSON.stringify(["account-token", account.provider, account.providerAccountId, field]);

export function createAccountSealer(options: AccountOptions | undefined, suite: CryptoSuite, getSecret: () => Secret): AccountSealer {
  const mode = options?.sealTokens;
  if (mode !== undefined && typeof mode !== "boolean") validate(suite, mode, "sealTokens");
  const unsealKey = options?.unsealKey;
  if (unsealKey !== undefined) {
    validate(suite, unsealKey, "unsealKey");
    if (mode !== undefined && typeof mode === "object" && mode.alg !== unsealKey.alg) {
      throw bad(`unsealKey is ${unsealKey.alg} but sealTokens is ${mode.alg}; they must use the same algorithm`);
    }
  }

  const firstSecret = (): string => {
    const secret = secretList(getSecret())[0];
    if (!secret) throw new AuthError("MissingSecret", "Set AUTH_SECRET (openssl rand -base64 33) or pass `secret` to defineAuth", 500);
    return secret;
  };

  return {
    async seal(account) {
      if (!mode) return account;
      const out: Account = { ...account };
      await Promise.all(
        FIELDS.map(async (field) => {
          const value = account[field];
          if (typeof value !== "string") return;
          out[field] = typeof mode === "object" ? await sealToWith(suite, mode, value, binding(account, field)) : await sealString(suite, value, firstSecret(), binding(account, field));
        }),
      );
      return out;
    },

    async open(account, field) {
      if (account === null || account === undefined) return null;
      if (!FIELDS.includes(field)) throw bad(`openAccountToken needs a field: ${FIELDS.join(", ")}`);
      if (typeof account !== "object" || typeof account.provider !== "string" || typeof account.providerAccountId !== "string") {
        throw bad("openAccountToken needs the account row, with `provider` and `providerAccountId`");
      }
      const value = account[field];
      if (value === null || value === undefined) return null;
      if (typeof value !== "string") return null;
      const bound = binding(account, field);
      if (value.startsWith("k1.")) {
        const secrets = secretList(getSecret());
        if (secrets.length === 0) throw new AuthError("MissingSecret", "Set AUTH_SECRET (openssl rand -base64 33) or pass `secret` to defineAuth", 500);
        return unsealString(suite, value, secrets, bound);
      }
      if (value.startsWith("kx1.")) {
        if (!unsealKey) {
          throw new AuthError("MissingUnsealKey", "This value is sealed to a public key. Pass the private key as `accounts.unsealKey` on the instance that reads it.", 500);
        }
        return openSealedStringWith(suite, unsealKey, value, bound);
      }
      return options?.requireSealed ? null : value;
    },
  };
}
