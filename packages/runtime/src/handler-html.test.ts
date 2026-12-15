// @vitest-environment node
import { describe, expect, it } from "vitest";
import {
  injectFlashNotice,
  keptLayoutSkipSet,
  parseRegionShell,
  regionReplaceScript,
  requestFlash,
  sealFlash,
} from "./handler-html.js";



describe("regionReplaceScript", () => {
  const payloadOf = (script: string): string => {
    const m = /var html=(".*?");var kinds=/s.exec(script);
    expect(m).not.toBeNull();
    return JSON.parse(m![1]);
  };

  it("embeds the HTML so it cannot close the script element or break the literal", () => {
    const html = `</script><script>alert(1)</script> & "q" \u2028 \u2029 <!-- x -->`;
    const script = regionReplaceScript("r1", html);
    // Only the wrapper's own tags may appear: the payload has no raw < or >.
    expect(script.match(/<\/script>/gi)).toHaveLength(1);
    expect(script.match(/<script/gi)).toHaveLength(1);
    expect(script).not.toContain("\u2028");
    expect(script).not.toContain("\u2029");
    expect(payloadOf(script)).toBe(html);
  });
});

const SECRET = "krate-test-flash-secret-0123456789";

// The same vector is pinned in internal/build/action_sidecar_test.go: what the
// Node sidecar and the Go host seal opens here, and what is sealed here (with
// the same iv) is byte for byte the same value.
const VECTOR_COOKIE = "f1.AAECAwQFBgcICQoLNMRqCThoX8jTTgQJBzm6CSFrKuLVl_9iDJExT5uNXk3I_WTb2uDyajXIkC9AXd7Lejj4BmIVdktPbWGmzQ";
const VECTOR_IV = new Uint8Array([0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]);

describe("sealed flash cookie", () => {
  const payload = { a: "act1", r: { error: "Name is required" } };

  it("matches the vector the Go host and the Node sidecar produce", async () => {
    expect(await sealFlash(SECRET, "act1", payload.r, VECTOR_IV)).toBe(VECTOR_COOKIE);
    const flash = await requestFlash(`krate_flash=${VECTOR_COOKIE}`, SECRET);
    expect(flash?.payload).toEqual(payload);
  });

  it("does not expose the returned state in the value, readable or as base64", async () => {
    const value = await sealFlash(SECRET, "act1", { error: "Nope", password: "S3cretPassw0rd" });
    for (const secret of ["S3cretPassw0rd", "Nope"]) {
      for (const form of [secret, Buffer.from(secret).toString("base64"), Buffer.from(secret).toString("base64url")]) {
        expect(value).not.toContain(form);
      }
    }
    const body = Buffer.from(value.slice(3), "base64url").toString("latin1");
    expect(body).not.toContain("S3cretPassw0rd");
    expect((await requestFlash(`krate_flash=${value}`, SECRET))?.payload.r).toEqual({ error: "Nope", password: "S3cretPassw0rd" });
  });

  it("never trusts an unsealed, tampered or foreign-key cookie", async () => {
    const plain = Buffer.from(JSON.stringify(payload), "utf-8").toString("base64url");
    expect(await requestFlash(`krate_flash=${plain}`, SECRET)).toBeNull();
    expect(await requestFlash(`krate_flash=${plain}.deadbeef`, SECRET)).toBeNull();
    expect(await requestFlash(`krate_flash=f1.${plain}`, SECRET)).toBeNull();
    expect(await requestFlash(`krate_flash=${await sealFlash("another-secret-another-secret", "act1", payload.r)}`, SECRET)).toBeNull();
    const flipped = VECTOR_COOKIE.slice(0, -3) + (VECTOR_COOKIE.endsWith("zQ") ? "AA" : "zQ") + VECTOR_COOKIE.slice(-1);
    expect(await requestFlash(`krate_flash=${flipped}`, SECRET)).toBeNull();
    expect(await requestFlash(`krate_flash=${VECTOR_COOKIE.slice(0, -10)}`, SECRET)).toBeNull();
    // Without a secret nothing is trusted, sealed or not.
    expect(await requestFlash(`krate_flash=${VECTOR_COOKIE}`, null)).toBeNull();
    expect(await requestFlash(`krate_flash=${VECTOR_COOKIE}`, "")).toBeNull();
  });
});

describe("injectFlashNotice", () => {

  it("escapes the message, the action id and the cookie value", () => {
    const out = injectFlashNotice(
      `<form action="/__krate/action/a&quot;b"></form>`,
      'v"><img src=x onerror=alert(1)>',
      { a: 'a&quot;b', r: "<script>alert(1)</script>" },
    )!;
    expect(out).not.toContain("<script>");
    expect(out).not.toContain("<img src=x");
    expect(out).toContain("&lt;script&gt;");
    expect(out).toContain('role="alert"');
  });

  it("renders a notice in the form that posted and skips secret-named fields", () => {
    const out = injectFlashNotice(
      `<html><body><form action="/__krate/action/act1"></form></body></html>`,
      "RAW",
      { a: "act1", r: { error: "Invalid", password: "S3cretPassw0rd", apiKey: "k" } },
    )!;
    expect(out).toContain("<p>Invalid</p>");
    expect(out).not.toContain("<p>S3cretPassw0rd</p>");
    expect(out).not.toContain("<p>k</p>");
    expect(out).toContain('data-krate-flash="RAW"');
  });

  it("holds the state in a hidden carrier when there is no form or nothing to show", () => {
    const noForm = injectFlashNotice(`<html><body><p>x</p></body></html>`, "RAW", { a: "act1", r: { error: "Invalid" } })!;
    expect(noForm).toBe(`<html><body><p>x</p><template data-krate-action="act1" data-krate-flash="RAW"></template></body></html>`);
    const noText = injectFlashNotice(`<body><form action="/__krate/action/act1"></form></body>`, "RAW", { a: "act1", r: { count: 3 } })!;
    expect(noText).not.toContain("krate-flash\"");
    expect(noText).toContain('<template data-krate-action="act1" data-krate-flash="RAW">');
    expect(injectFlashNotice(`<p>no body</p>`, "RAW", { a: "act1", r: { count: 3 } })).toBeNull();
  });
});

describe("keptLayoutSkipSet", () => {
  it("skips regions outside the kept layout children marker and keeps inner/slot/page regions", () => {
    const shell =
      "<html><body><div id='root'>" +
      "<nav><!--region:nav-user-->u<!--/region:nav-user--></nav>" +
      "<!--ks:modal--><!--region:slot-r-->s<!--/region:slot-r--><!--/ks:modal-->" +
      "<!--kl:L1--><main><!--region:inner-->p<!--/region:inner--></main><!--/kl:L1-->" +
      "</div></body></html>";
    const info = parseRegionShell(shell);
    const skip = keptLayoutSkipSet(info, "L1");
    expect([...skip]).toEqual(["nav-user"]);
    expect(keptLayoutSkipSet(info, "").size).toBe(0);
    expect(keptLayoutSkipSet(info, "UNKNOWN").size).toBe(0);
  });
});
