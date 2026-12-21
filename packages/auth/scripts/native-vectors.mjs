// Writes what this package produces and answers, for the Krate server's Rust
// implementation to reproduce (crates/krate-serve/src/auth). Run it after a
// change to tokens, sealing, patterns or the middleware:
//   pnpm --filter @krate/auth vectors
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { fileURLToPath, pathToFileURL } from "node:url";
import { build } from "esbuild";

const root = fileURLToPath(new URL("..", import.meta.url));
const out = fileURLToPath(new URL("../../../crates/krate-serve/tests/fixtures/auth-vectors.json", import.meta.url));
const dir = mkdtempSync(`${root}.vectors-`);

try {
  await build({
    stdin: {
      resolveDir: `${root}src`,
      contents: `
        export { defineAuth, matchesPath, createCryptoSuite } from "./index.ts";
        export { encodeToken, decodeToken, keyId } from "./crypto.ts";
        export { b64urlEncode, utf8 } from "./bytes.ts";
        export { describeAuth } from "./native.ts";
        export { sealTo } from "./seal.ts";
        export { pqc } from "./pqc/index.ts";
      `,
    },
    outfile: `${dir}/lib.mjs`,
    bundle: true,
    format: "esm",
    platform: "node",
    logLevel: "warning",
  });
  const lib = await import(pathToFileURL(`${dir}/lib.mjs`).href);
  writeFileSync(out, JSON.stringify(await vectors(lib), null, 1) + "\n");
} finally {
  rmSync(dir, { recursive: true, force: true });
}

async function vectors({ defineAuth, matchesPath, createCryptoSuite, encodeToken, decodeToken, keyId, b64urlEncode, utf8, describeAuth, sealTo, pqc }) {
  const suite = createCryptoSuite([pqc()]);
  const b64 = b64urlEncode;
  const salt = "krate-auth.session-token";
  const NEW = "new-secret-with-plenty-of-entropy-0123456789";
  const OLD = "old-secret-with-plenty-of-entropy-0123456789";
  const T0 = 1_800_000_000;
  const user = { sub: "user-1", name: "Ada \u00E9\u{1F600}", email: "ada@example.test", picture: null, role: "admin" };
  const mint = (token, extra = {}) => encodeToken({ token, secret: NEW, salt, maxAge: 3600, now: T0 * 1000, ...extra });

  const minted = await mint(user);
  const [header, , ...rest] = minted.split(".");
  // The header is authenticated, so a token without a kid is minted, not edited.
  const noKid = async (secret) => {
    const h = b64(JSON.stringify({ alg: "dir", enc: "A256GCM", typ: "JWT" }));
    const iv = suite.randomBytes(12);
    const key = await suite.hash("SHA-256").hkdf(utf8(secret), utf8(salt), utf8(`Krate Auth Generated Encryption Key (${salt})`), 32);
    const sealed = await suite.aead("A256GCM").seal(key, iv, utf8(JSON.stringify({ ...user, iat: T0, exp: T0 + 3600 })), utf8(h));
    return [h, "", b64(iv), b64(sealed.subarray(0, -16)), b64(sealed.subarray(-16))].join(".");
  };
  const tokens = [];
  const token = async (name, value, secrets = [NEW], now = T0 + 10) =>
    tokens.push({ name, token: value, secrets, now, claims: await decodeToken({ token: value, secret: secrets, salt, now: now * 1000 }) });
  await token("minted", minted);
  await token("last valid second", minted, [NEW], T0 + 3599);
  await token("expired", minted, [NEW], T0 + 3600);
  await token("rotated secret", await mint(user, { secret: OLD }), [NEW, OLD]);
  await token("wrong secret", await mint(user, { secret: OLD }));
  await token("no key id", await noKid(OLD), [NEW, OLD]);
  await token("no key id, wrong secret", await noKid(OLD));
  await token("no expiry", await mint(user, { maxAge: undefined }), [NEW], T0 + 1e8);
  await token("not yet valid", await mint({ ...user, nbf: T0 + 100 }));
  await token("valid from now", await mint({ ...user, nbf: T0 + 10 }));
  await token("other cookie", await mint(user, { salt: "krate-auth.state" }));
  await token("large", await mint({ ...user, note: "x".repeat(6000) }));
  await token("no subject", await mint({ name: "nobody" }));
  await token("plain user", await mint({ ...user, role: "member" }));
  await token("edited header", [b64(JSON.stringify({ alg: "dir", enc: "A256GCM", typ: "JWT" })), "", ...rest].join("."));
  await token("wrapped key", [header, "AAAA", ...rest].join("."));
  const secureName = `__Secure-${salt}`;
  tokens.push({ name: "secure cookie", token: await mint(user, { salt: secureName }), secrets: [NEW], now: T0 + 10, claims: null });

  const keyIds = await Promise.all([NEW, OLD, "short", "\u00FCnicode-secret"].map(async (secret) => ({ secret, kid: await keyId(suite, secret) })));

  const sources = ["/", "", "/dashboard", "/dashboard/", "/users/:id", "/users/*", "/users/*/edit", "/docs/**", "/docs/:path*", "/docs/**/x", "/files/:rest+", "/shop/:item?", "/a.b", "/a+b/(c)", "/:bad-name", "/caf\u00E9", "//"];
  const paths = ["/", "/dashboard", "/dashboard/", "/dashboard/a/b", "/dashboards", "/Dashboard", "/users", "/users/1", "/users/1/", "/users/1/edit", "/docs", "/docs/", "/docs/a/b", "/files", "/files/a", "/files/a/b", "/shop", "/shop/x", "/shop/x/y", "/a.b", "/aXb", "/a+b/(c)", "/:bad-name", "/caf\u00E9"];
  const patterns = sources.flatMap((s) => paths.map((p) => [s, p, matchesPath(s, p)]));

  process.env.NODE_ENV = "test";
  for (const name of ["AUTH_URL", "NEXTAUTH_URL", "AUTH_SECRET", "NEXTAUTH_SECRET"]) delete process.env[name];
  const auth = defineAuth({
    secret: NEW,
    pages: { signIn: "/login?from=app" },
    logger: { warn() {}, error() {} },
    providers: [{ id: "credentials", type: "credentials", name: "Password", credentials: {}, authorize: () => null }],
    protect: [
      { source: "/admin", roles: ["admin"], status: 404 },
      { source: "/staff", roles: ["admin", "staff"] },
      { source: "/api/private", status: 401 },
      { source: "/account", redirect: "https://id.example.test/start?a=1" },
      { source: "/hidden", status: 403 },
      { source: "/dashboard" },
      { source: "/api/data" },
    ],
  });
  const named = (name) => tokens.find((t) => t.name === name).token;
  const middleware = [];
  const RealDate = Date.now;
  Date.now = () => (T0 + 10) * 1000;
  try {
    for (const path of ["/", "/admin", "/admin/x", "/staff", "/api/private", "/account?tab=1", "/hidden", "/dashboard/a%20b?x=1&y=%26", "/api/data", "/api/auth/session", "/public"]) {
      for (const [who, accept] of [[null, null], [null, "application/json"], ["minted", null], ["plain user", null], ["no subject", null]]) {
        const headers = {};
        if (who) headers.cookie = `${salt}=${named(who)}`;
        if (accept) headers.accept = accept;
        const res = await auth.middleware(new Request(`http://app.test${path}`, { headers }));
        middleware.push({ path, token: who && named(who), accept, now: T0 + 10, status: res ? res.status : 0, location: res?.headers.get("location") ?? null });
      }
    }
  } finally {
    Date.now = RealDate;
  }

  const seed = (n, fill) => new Uint8Array(n).map((_, i) => (i * 7 + fill) & 0xFF);
  const signatures = [];
  for (const alg of ["ML-DSA-44", "ML-DSA-65", "ML-DSA-87"]) {
    const scheme = suite.signature(alg);
    const { privateKey, publicKey } = await scheme.generateKey(seed(32, 1));
    const message = utf8(`signed with ${alg}`);
    signatures.push({ alg, privateKey: b64(privateKey), publicKey: b64(publicKey), message: b64(message), signature: b64(await scheme.sign(privateKey, message)) });
  }
  const kems = [];
  for (const alg of ["ML-KEM-768", "ML-KEM-1024", "X-Wing"]) {
    const kem = suite.kem(alg);
    const { privateKey, publicKey } = await kem.generateKey(seed(kem.seedLength, 2));
    const { sharedSecret, ciphertext } = await kem.encapsulate(publicKey);
    const plaintext = utf8("refresh-token \u{1F511}");
    const context = "account:github";
    const sealed = await sealTo({ alg, publicKey: b64(publicKey) }, plaintext, { crypto: [pqc()], context });
    kems.push({ alg, privateKey: b64(privateKey), publicKey: b64(publicKey), ciphertext: b64(ciphertext), sharedSecret: b64(sharedSecret), plaintext: b64(plaintext), context, sealed });
  }
  return { salt, tokens, keyIds, patterns, descriptor: describeAuth(auth.config()), middleware, signatures, kems };
}
