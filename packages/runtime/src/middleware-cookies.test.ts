import { describe, expect, it } from "vitest";
import { mergeCookieHeader, splitSetCookieList } from "./middleware-cookies.js";

describe("x-middleware-set-cookie", () => {
  it("splits comma-joined Set-Cookie lines but not Expires dates", () => {
    expect(splitSetCookieList("a=1; Expires=Thu, 01 Jan 1970 00:00:00 GMT, b=2; Path=/,c=3")).toEqual([
      "a=1; Expires=Thu, 01 Jan 1970 00:00:00 GMT",
      "b=2; Path=/",
      "c=3",
    ]);
  });

  it("merges set cookies into the request and drops expired ones", () => {
    const merged = mergeCookieHeader("keep=1; theme=light; old=2", ["theme=dark; Path=/; SameSite=lax,old=; Max-Age=0"]);
    expect(merged).toBe("keep=1; theme=dark");
  });
});
