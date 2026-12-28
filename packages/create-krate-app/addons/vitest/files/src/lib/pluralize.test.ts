import { describe, expect, it } from "vitest";
import { pluralize } from "./pluralize";

describe("pluralize", () => {
  it("picks the form that fits the count", () => {
    expect(pluralize(1, "note")).toBe("1 note");
    expect(pluralize(0, "note")).toBe("0 notes");
    expect(pluralize(2, "entry", "entries")).toBe("2 entries");
  });
});
