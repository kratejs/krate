import { afterEach, describe, expect, it, vi } from "vitest";
import { createClient, type Client } from "../src/client.js";
import { hostSignal } from "../src/host.js";
import { KrateError, isKrateError } from "../src/errors.js";
import { createFakeHost } from "./fakeserver.js";
import { deferred, flushAll, tick } from "./helpers.js";

let client: Client | undefined;
afterEach(() => {
  client?.close();
  client = undefined;
  vi.useRealTimers();
});

function setup(registry: Parameters<typeof createFakeHost>[0], signals: Record<string, unknown> = {}) {
  const host = createFakeHost(registry, signals);
  client = createClient({ fetch: host.fetch, windowId: "w1" });
  return { host, c: client };
}

const callCount = (h: { requests: string[] }) => h.requests.filter((r) => r === "POST /__krate/call").length;

describe("call", () => {
  it("round trips values including blobs", async () => {
    const { c, host } = setup({ "m.Echo": (a) => a });
    const out = await c.call<any[]>("m.Echo", [1, new Uint8Array([1, 2]), new Date(5), new Map([["a", 1]])]);
    expect(out[0]).toBe(1);
    expect(Array.from(out[1])).toEqual([1, 2]);
    expect(out[2]).toEqual(new Date(5));
    expect(out[3]).toEqual(new Map([["a", 1]]));
    expect(host.windows[0]).toBe("w1");
  });

  it("batches calls from the same tick into one request", async () => {
    const { c, host } = setup({ "m.A": () => "a", "m.B": () => "b", "m.C": () => "c" });
    const r = await Promise.all([c.call("m.A"), c.call("m.B"), c.call("m.C")]);
    expect(r).toEqual(["a", "b", "c"]);
    expect(callCount(host)).toBe(1);
    expect(host.batches[0]).toHaveLength(3);
  });
});

describe("errors", () => {
  it("maps err frames to KrateError", async () => {
    const { c } = setup({
      "m.Nope": () => {
        throw new KrateError("not_found", "no such task", { id: 3 });
      },
      "m.Boom": () => {
        throw new Error("kaput");
      },
    });
    const e = await c.call("m.Nope").catch((x) => x);
    expect(e).toBeInstanceOf(KrateError);
    expect(e).toBeInstanceOf(Error);
    expect(e).toMatchObject({ code: "not_found", message: "no such task", data: { id: 3 } });
    expect(await c.call("m.Boom").catch((x) => x)).toMatchObject({ code: "internal", message: "kaput" });
    expect(await c.call("m.Missing").catch((x) => x)).toMatchObject({ code: "not_found" });
  });
});

describe("cancellation", () => {

  it("abort during a call rejects and posts cancel", async () => {
    const gate = deferred();
    let sawAbort = false;
    const { c, host } = setup({
      "m.Slow": (_a, ctx) => {
        ctx.signal.addEventListener("abort", () => (sawAbort = true));
        return gate.promise;
      },
    });
    const ac = new AbortController();
    const p = c.call("m.Slow", [], { signal: ac.signal });
    await flushAll();
    ac.abort();
    await expect(p).rejects.toMatchObject({ name: "AbortError" });
    await flushAll();
    expect(host.requests).toContain("POST /__krate/cancel");
    expect(host.cancelledIds).toHaveLength(1);
    expect(sawAbort).toBe(true);
    gate.resolve();
  });
});

describe("streams", () => {

  it("breaking out sends cancel and closes the fetch", async () => {
    let cleaned = false;
    async function* forever() {
      try {
        for (let i = 0; ; i++) {
          await tick();
          yield i;
        }
      } finally {
        cleaned = true;
      }
    }
    const { c, host } = setup({ "m.Forever": () => forever() });
    for await (const v of c.stream<number>("m.Forever")) {
      if (v === 2) break;
    }
    await flushAll();
    expect(host.cancelledStreams).toEqual(["s1"]);
    expect(host.closedStreams).toEqual(["s1"]);
    expect(cleaned).toBe(true);
  });
});

describe("signals", () => {
  it("isolates listener failures from other listeners and later host updates", async () => {
    const report = vi.spyOn(console, "error").mockImplementation(() => {});
    try {
      const { c, host } = setup({}, { "m.Level": 0 });
      const level = c.signal<number>("m.Level");
      const failure = new Error("render failed");
      level.subscribe((v) => {
        if (v === 1) throw failure;
      });
      const seen: number[] = [];
      level.subscribe((v) => seen.push(v));
      await flushAll();
      host.setSignal("m.Level", 1);
      host.setSignal("m.Level", 2);
      await flushAll();
      expect(seen).toEqual([0, 1, 2]);
      expect(level()).toBe(2);
      expect(host.signalConnections).toHaveLength(1);
      expect(report).toHaveBeenCalledWith(failure);
    } finally {
      report.mockRestore();
    }
  });

  it("never delivers an older host value after a subscriber publishes the next one", () => {
    const s = hostSignal(0);
    s.subscribe((n) => {
      if (n === 1) s.update((value) => value + 1);
    });
    const seen: number[] = [];
    s.subscribe((n) => seen.push(n));
    s.set(1);
    expect(s.get()).toBe(2);
    expect(seen.at(-1)).toBe(2);
  });

  it("notifies later host subscribers before propagating the first listener error", () => {
    const s = hostSignal(0);
    const failure = new Error("listener failed");
    s.subscribe(() => {
      throw failure;
    });
    const seen: number[] = [];
    s.subscribe((v) => seen.push(v));
    expect(() => s.set(1)).toThrow(failure);
    expect(seen).toEqual([1]);
  });

  it("replays current state for a replacement client with the same window ID", async () => {
    const { c, host } = setup({}, { "m.Level": 0 });
    const old = c.signal<number>("m.Level");
    await flushAll();
    host.setSignal("m.Level", 1);
    c.close();
    host.setSignal("m.Level", 2);
    client = createClient({ fetch: host.fetch, windowId: "w1" });
    const next = client.signal<number>("m.Level");
    await flushAll();
    expect(next()).toBe(2);
    for (let n = 3; n <= 100; n++) host.setSignal("m.Level", n);
    await flushAll();
    expect(next()).toBe(100);
    expect(old()).toBe(0);
    expect(host.signalConnections).toHaveLength(2);
  });

  it("delivers initial values and changes on one connection", async () => {
    const { c, host } = setup({}, { "m.Count": 1, "m.Name": "a" });
    const count = c.signal<number>("m.Count");
    const name = c.signal<string>("m.Name");
    expect(count()).toBeUndefined();
    const seen: number[] = [];
    count.subscribe((v) => seen.push(v));
    await flushAll();
    expect(count()).toBe(1);
    expect(name()).toBe("a");
    expect(host.signalConnections).toEqual([["m.Count", "m.Name"]]);
    host.setSignal("m.Count", 2);
    await flushAll();
    expect(count()).toBe(2);
    expect(seen).toEqual([1, 2]);
  });
});

describe("isKrateError", () => {
  it("knows the error of another copy of this module", () => {
    class KrateErrorOfTheStubs extends Error {
      readonly code = "permission_denied";
      override name = "KrateError";
    }
    expect(isKrateError(new KrateErrorOfTheStubs("no"))).toBe(true);
    expect(isKrateError(new KrateError("internal", "x"))).toBe(true);
    for (const other of [new Error("x"), Object.assign(new Error("x"), { code: "ENOENT" }), { name: "KrateError", code: "x" }, null]) {
      expect(isKrateError(other)).toBe(false);
    }
  });
});
