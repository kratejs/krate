// @vitest-environment node
import fs from "node:fs";
import http from "node:http";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import zlib from "node:zlib";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { createNodeStaticLayer, listenHost, listenPort, nodeRequestListener } from "./node-server.js";
import { textBody } from "./plain-body.js";
import type { KrateHandler } from "./server-handler.js";

let tmp: string;
let dist: string;

function write(rel: string, data: string | Buffer) {
  const f = path.join(dist, rel);
  fs.mkdirSync(path.dirname(f), { recursive: true });
  fs.writeFileSync(f, data);
}

beforeAll(() => {
  tmp = fs.mkdtempSync(path.join(os.tmpdir(), "krate-node-server-"));
  dist = path.join(tmp, "dist");
  write("index.html", "<h1>home</h1>");
  write("about/index.html", "<h1>about</h1>");
  write("empty/readme.txt", "no index here");
  write("app.abc123.js", "console.log('0123456789');");
  write("app.abc123.js.gz", zlib.gzipSync("gz-body"));
  write("app.abc123.js.br", zlib.brotliCompressSync("br-body"));
  write("data.bin", Buffer.from("0123456789"));
  write("blank.js", "");
  write("logo.png", Buffer.from("not really a png"));
  write("page.html", "<p>page</p>");
  write(".env", "SECRET=1");
  write(".well-known/security.txt", "Contact: a@example.com");
  write(".krate/manifest.json", "{}");
  write("server-manifest.json", "{}");
  write("api-node/hello.mjs", "export {}");
  fs.writeFileSync(path.join(tmp, "outside.txt"), "outside the site");
  fs.symlinkSync(path.join(tmp, "outside.txt"), path.join(dist, "escape.txt"));
});

afterAll(() => {
  fs.rmSync(tmp, { recursive: true, force: true });
});

function req(url: string, init: RequestInit = {}): Request {
  return new Request("http://localhost" + url, init);
}

describe("listenPort", () => {
  it("takes PORT, 0 for any free port, else the configured one", () => {
    expect(listenPort({ PORT: "8080" }, 4000)).toBe(8080);
    expect(listenPort({ PORT: "0" }, 4000)).toBe(0);
    expect(listenPort({ PORT: "" }, 4000)).toBe(4000);
    expect(listenPort({ PORT: "x" })).toBe(3000);
    expect(listenPort({})).toBe(3000);
  });
});

describe("createNodeStaticLayer", () => {
  const layer = () => createNodeStaticLayer(dist);

  it("serves a file with type, length, validators and range support", async () => {
    const r = (await layer().serve(req("/data.bin"), "/data.bin"))!;
    expect(r.status).toBe(200);
    expect(r.headers.get("content-type")).toBe("application/octet-stream");
    expect(r.headers.get("content-length")).toBe("10");
    expect(r.headers.get("accept-ranges")).toBe("bytes");
    expect(r.headers.get("last-modified")).toMatch(/GMT$/);
    expect(await r.text()).toBe("0123456789");
  });

  it("serves an empty file", async () => {
    for (const method of ["GET", "HEAD"]) {
      const r = (await layer().serve(req("/blank.js", { method }), "/blank.js"))!;
      expect(r.status).toBe(200);
      expect(r.headers.get("content-type")).toMatch(/javascript/);
      expect(r.headers.get("content-length")).toBe("0");
      expect(await r.text()).toBe("");
    }
  });

  it.each([
    ["dotfile", "/.env"],
    ["encoded dotfile", "/%2eenv"],
    ["dotfile inside a path", "/about/../.env"],
    ["krate internals", "/.krate/manifest.json"],
    ["server manifest", "/server-manifest.json"],
    ["api bundles", "/api-node/hello.mjs"],
    ["parent traversal", "/../outside.txt"],
    ["encoded traversal", "/%2e%2e/outside.txt"],
    ["backslash traversal", "/..%5coutside.txt"],
    ["symlink out of the site", "/escape.txt"],
    ["null byte", "/data.bin%00.html"],
  ])("does not serve %s", async (_name, p) => {
    const l = layer();
    expect(await l.serve(req(p), decodeURIComponentSafe(p))).toBeNull();
    expect(await l.exists(decodeURIComponentSafe(p))).toBe(false);
  });
});

function decodeURIComponentSafe(p: string): string {
  try {
    return decodeURIComponent(p);
  } catch {
    return p;
  }
}

// HTTP-level behaviour: requestFromNode and writeResponse through a real socket.

interface Reply {
  status: number;
  headers: http.IncomingHttpHeaders;
  rawHeaders: string[];
  body: Buffer;
}

function listen(server: http.Server): Promise<number> {
  return new Promise((resolve) => server.listen(0, "127.0.0.1", () => resolve((server.address() as net.AddressInfo).port)));
}

function call(port: number, p: string, headers: Record<string, string> = {}, opts: { method?: string; body?: string } = {}): Promise<Reply> {
  return new Promise((resolve, reject) => {
    const r = http.request({ host: "127.0.0.1", port, path: p, method: opts.method || "GET", headers }, (res) => {
      const chunks: Buffer[] = [];
      res.on("data", (c) => chunks.push(c));
      res.on("end", () => resolve({ status: res.statusCode || 0, headers: res.headers, rawHeaders: res.rawHeaders, body: Buffer.concat(chunks) }));
      res.on("error", reject);
    });
    r.on("error", reject);
    if (opts.body !== undefined) r.write(opts.body);
    r.end();
  });
}

async function withServer<T>(handler: KrateHandler, trustProxy: boolean, fn: (port: number) => Promise<T>): Promise<T> {
  const server = http.createServer(nodeRequestListener(handler, trustProxy));
  const port = await listen(server);
  try {
    return await fn(port);
  } finally {
    server.closeAllConnections();
    await new Promise((ok) => server.close(ok));
  }
}

describe("requestFromNode", () => {
  const echo: KrateHandler = async (request) =>
    Response.json({
      url: request.url,
      method: request.method,
      xff: request.headers.get("x-forwarded-for"),
      host: request.headers.get("x-forwarded-host"),
      proto: request.headers.get("x-forwarded-proto"),
      forwarded: request.headers.get("forwarded"),
      realIp: request.headers.get("x-real-ip"),
      body: request.method === "POST" ? await request.text() : null,
      cookie: request.headers.get("cookie"),
    });

  it("replaces client-supplied forwarding headers with what the socket shows", async () => {
    await withServer(echo, false, async (port) => {
      const r = await call(port, "/p?q=1", {
        "x-forwarded-for": "1.2.3.4",
        "x-forwarded-host": "evil.example",
        "x-forwarded-proto": "https",
        forwarded: "for=1.2.3.4",
        "x-real-ip": "1.2.3.4",
        host: "site.test",
      });
      const j = JSON.parse(r.body.toString());
      expect(j.xff).toBe("127.0.0.1");
      expect(j.host).toBe("site.test");
      expect(j.proto).toBe("http");
      expect(j.forwarded).toBeNull();
      expect(j.realIp).toBeNull();
      expect(j.url).toBe("http://site.test/p?q=1");
    });
  });

  it("compresses dynamic HTML with brotli when the client accepts br", async () => {
    const body = "<!doctype html><html><body>" + "hello world ".repeat(200) + "</body></html>";
    const htmlHandler: KrateHandler = async () =>
      new Response(body, { headers: { "content-type": "text/html; charset=utf-8" } });
    await withServer(htmlHandler, false, async (port) => {
      const r = await call(port, "/", { "accept-encoding": "br, gzip" });
      expect(r.headers["content-encoding"]).toBe("br");
      expect(zlib.brotliDecompressSync(r.body).toString("utf8")).toBe(body);
    });
  });
});

describe("a finished text", () => {
  const text = "<p>caf\u00E9 " + "hello ".repeat(100) + "</p>";
  const page: KrateHandler = async () => textBody(text, { status: 201, headers: { "content-type": "text/html; charset=utf-8" } });

  it("goes out whole, with its length in bytes", async () => {
    await withServer(page, false, async (port) => {
      const r = await call(port, "/");
      expect([r.status, r.body.toString()]).toEqual([201, text]);
      expect(r.headers["content-length"]).toBe(String(Buffer.byteLength(text)));
      expect(r.headers["transfer-encoding"]).toBeUndefined();
    });
  });

  it("is compressed, and stays out of the answer to HEAD", async () => {
    await withServer(page, false, async (port) => {
      const gz = await call(port, "/", { "accept-encoding": "gzip" });
      expect(gz.headers["content-encoding"]).toBe("gzip");
      expect(gz.headers["content-length"]).toBeUndefined();
      expect(zlib.gunzipSync(gz.body).toString()).toBe(text);
      expect((await call(port, "/", {}, { method: "HEAD" })).body).toHaveLength(0);
    });
  });

  it("is not sent for a response that replaced it", async () => {
    const other: KrateHandler = async (r) => {
      const res = await page(r);
      return new Response((await res.text()).toUpperCase(), res);
    };
    await withServer(other, false, async (port) => {
      expect((await call(port, "/")).body.toString()).toBe(text.toUpperCase());
    });
  });
});

describe("listenHost", () => {
  it("does not take a container's own name for a choice", () => {
    expect(listenHost({}, "box")).toBe("0.0.0.0");
    expect(listenHost({ HOSTNAME: "box" }, "box")).toBe("0.0.0.0");
    expect(listenHost({ HOSTNAME: "127.0.0.1" }, "box")).toBe("127.0.0.1");
    expect(listenHost({ HOST: "::1", HOSTNAME: "box" }, "box")).toBe("::1");
  });
});
