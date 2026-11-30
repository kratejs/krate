import { describe, expect, it } from "vitest";
import { installFakeHost } from "./sdkhost.js";
import { getView, main, pane, split } from "../src/window.js";

describe("window layout", () => {
  it("sends a fixed-size pane with its width or height", async () => {
    const { seen } = installFakeHost({ "krate/window.setLayout": () => null });
    await main().setLayout(
      split("vertical", pane("title", { height: 40 }), split("horizontal", pane(getView("side"), { width: 240, minHeight: 100 }), pane("main"), 0.3)),
    );
    expect(seen).toHaveLength(1);
    expect(seen[0].args).toEqual([
      "main",
      {
        direction: "vertical",
        first: { view: "title", height: 40 },
        second: {
          direction: "horizontal",
          ratio: 0.3,
          first: { view: "side", width: 240, minHeight: 100 },
          second: { view: "main" },
        },
      },
    ]);
  });
});
