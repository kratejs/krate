import { describe, expect, it } from "vitest";
import { plainLines } from "./highlight";

const wrappers = (html: string) => (html.match(/<span class="line[ "]/g) || []).length;

describe("highlight line wrappers", () => {
  it("omits line wrappers when no spec is given", () => {
    expect(wrappers(plainLines("a=1\nb=2"))).toBe(0);
  });

  it("wraps every line for a spec that marks none", () => {
    for (const spec of ["", "0", "99"]) {
      const html = plainLines("a=1\nb=2", spec);
      expect(wrappers(html)).toBe(2);
      expect(html).not.toContain("line hl");
    }
  });

  it("marks the lines a spec names", () => {
    const html = plainLines("a=1\nb=2", "2");
    expect(wrappers(html)).toBe(2);
    expect(html.indexOf('<span class="line hl">')).toBeGreaterThan(html.indexOf('<span class="line">'));
  });
});
