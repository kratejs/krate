import { afterEach, describe, expect, it } from "vitest";
import { createClient, type Client } from "../src/client.js";
import { setClient } from "../src/index.js";
import { write, writeMixed } from "../src/clipboard.js";
import { createFakeHost } from "./fakeserver.js";

let client: Client | undefined;
afterEach(() => {
  client?.close();
  client = undefined;
});

function use(handler: (a: unknown[]) => unknown) {
  const host = createFakeHost({ "krate/clipboard.write": handler });
  client = createClient({ fetch: host.fetch, windowId: "w1" });
  setClient(client);
}

describe("clipboard.write", () => {
  it("sends image bytes and files and resolves to the applied fields", async () => {
    let seen: any;
    use((a) => {
      seen = a[0];
      return ["text", "image", "files"];
    });
    const png = new Uint8Array([137, 80, 78, 71]);
    const applied = await write({ text: "hi", image: png, files: ["/tmp/a.png"] });
    expect(applied).toEqual(["text", "image", "files"]);
    expect(Array.from(seen.image)).toEqual([137, 80, 78, 71]);
    expect(seen.files).toEqual(["/tmp/a.png"]);
  });

  it("writeMixed rejects when an older shell ignored the new fields", async () => {
    use(() => null);
    await expect(writeMixed({ text: "hi", image: new Uint8Array([1]) })).rejects.toThrow(/ignored text, image/);
  });

  it("writeMixed resolves when every field was applied", async () => {
    use(() => ["text", "files"]);
    await expect(writeMixed({ text: "hi", html: "", files: ["/a"] })).resolves.toEqual(["text", "files"]);
  });
});
