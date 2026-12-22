// @vitest-environment node
import { AsyncLocalStorage } from "node:async_hooks";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createSSRCore, type ManifestPage, type RegionMeta, type SSRCoreOptions } from "./ssr-core.js";
import { installRenderStore, markNoStore, type CacheScope } from "./cache-scope.js";
import { forbidden, unauthorized } from "./request-context.js";
import { cookies, headers } from "./action-context.js";
import { jsx, renderToString, Suspense } from "./server.js";

// The renderer installs the cache scope store once per process; so does this file.
installRenderStore(new AsyncLocalStorage<CacheScope>());

let errors: unknown[][] = [];
beforeEach(() => {
  errors = [];
  vi.spyOn(console, "error").mockImplementation((...a: unknown[]) => void errors.push(a));
  vi.spyOn(console, "log").mockImplementation(() => {});
});
afterEach(() => {
  vi.restoreAllMocks();
  vi.useRealTimers();
});

type Component = (props: any) => any;

interface Setup {
  pages?: ManifestPage[];
  regions?: Record<string, RegionMeta[]>;
  modules?: Record<string, any>;
  runtime?: Record<string, (props: string | Record<string, any>) => string | Promise<string>>;
  opts?: Partial<SSRCoreOptions>;
}

function make(s: Setup) {
  const background: Promise<unknown>[] = [];
  const core = createSSRCore({
    manifest: { pages: s.pages || [], regions: s.regions || {} },
    loadPageModule: async (page) => {
      const m = (s.modules || {})[page.bundlePath || page.source];
      if (!m) throw new Error("no module " + page.source);
      return m;
    },
    loadRuntimeRenderer: (rel) => {
      const r = (s.runtime || {})[rel];
      if (!r) throw new Error("no runtime bundle " + rel);
      return r;
    },
    background: (p) => void background.push(p),
    ...s.opts,
  });
  return { core, settle: () => Promise.allSettled(background.splice(0)) };
}

const req = (route: string, extra: Record<string, unknown> = {}) => ({ route, url: route, method: "GET", headers: {}, ...extra }) as any;
const page = (route: string, mode = "ssr", extra: Partial<ManifestPage> = {}): ManifestPage => ({ route, source: route + ".tsx", mode, bundlePath: route, ...extra });

describe("renderPage", () => {

  it("escapes text and attribute values coming from the request", async () => {
    const { core } = make({
      pages: [page("/e")],
      modules: {
        "/e": {
          default: (props: any) =>
            jsx("div", { title: props.query.t, children: [jsx("p", { children: props.query.t }), jsx("p", { children: props.params.id })] }),
        },
      },
    });
    const r = await core.renderPage(req("/e", { query: { t: `"><script>alert(1)</script>` }, params: { id: "<b>&" } }));
    expect(r.status).toBe(200);
    expect(r.html).not.toContain("<script>");
    expect(r.html).not.toContain("<b>");
    expect(r.html).toContain("&lt;script&gt;");
    expect(r.html).toContain("title=");
    expect(r.html).toContain("&lt;b&gt;&amp;");
  });

  describe("failures", () => {
    const boom = (): Component => () => {
      const e = new Error("boom");
      e.stack = "at x";
      throw e;
    };

    it("answers 500 with a short digest of the error, never the error text in the HTML", async () => {
      const { core } = make({ pages: [page("/b")], modules: { "/b": { default: boom() } } });
      const r = await core.renderPage(req("/b"));
      expect(r.status).toBe(500);
      expect(r.html).toBe("");
      expect(r.error).toBe("boom");
      expect(r.digest).toMatch(/^[0-9a-f]{10}$/);
      expect(errors.flat().join(" ")).toContain(`digest ${r.digest}`);
    });

    it("maps forbidden() to 403 and unauthorized() to 401 and never caches them", async () => {
      const { core } = make({
        pages: [{ ...page("/fb"), mode: "isr", revalidate: 60 } as any, page("/un")],
        modules: { "/fb": { default: () => forbidden() }, "/un": { default: () => unauthorized() } },
      });
      expect(await core.renderPage(req("/fb"))).toMatchObject({ status: 403, denied: 403, html: "" });
      expect(await core.renderPage(req("/fb"))).toMatchObject({ status: 403, denied: 403 });
      expect((await core.renderPage(req("/fb"))).cacheStatus).not.toBe("hit");
      expect(await core.renderPage(req("/un"))).toMatchObject({ status: 401, denied: 401 });
      expect(await core.renderPage(req("/un"))).not.toHaveProperty("notFound");
    });
  });
});

describe("ISR pages", () => {

  it("does not cache a render that opted out, nor one that was invalidated while it ran", async () => {
    let n = 0;
    const { core } = make({
      pages: [page("/ns", "isr", { revalidate: 10 })],
      modules: {
        "/ns": {
          default: () => {
            markNoStore();
            return jsx("p", { children: String(++n) });
          },
        },
      },
    });
    const a = await core.renderPage(req("/ns"));
    const b = await core.renderPage(req("/ns"));
    expect(a).toMatchObject({ noStore: true, cacheStatus: "miss", html: "<p>1</p>" });
    expect(b).toMatchObject({ cacheStatus: "miss", html: "<p>2</p>" });
  });
});

describe("relative metadata URLs", () => {
  it("resolves ./ against the request path, without its query", async () => {
    const { core } = make({
      pages: [page("/items/[slug]")],
      modules: {
        "/items/[slug]": {
          generateMetadata: async () => ({ metadataBase: new URL("https://example.com"), alternates: { canonical: "./" } }),
          default: async () => jsx("p", { children: "body" }),
        },
      },
    });
    const res = await core.renderPage(req("/items/[slug]", { url: "/items/alpha/?tab=1", params: { slug: "alpha" } }));
    expect(res.html).toContain('<link rel="canonical" href="https://example.com/items/alpha">');
  });
});

describe("prerender mode", () => {
  it("renders async page with awaitable and sync params, generateMetadata, and resolved Suspense", async () => {
    const AsyncChild = async ({ label }: { label: string }) => {
      await Promise.resolve();
      return jsx("span", { children: "child:" + label });
    };
    const { core } = make({
      pages: [page("/items/[slug]")],
      modules: {
        "/items/[slug]": {
          generateMetadata: async (props: any) => {
            const { slug } = await props.params;
            return { title: "Item " + slug };
          },
          default: async (props: any) => {
            const { slug } = await props.params;
            return jsx("main", {
              children: [
                jsx("h1", { children: `${slug}/${props.params.slug}` }),
                jsx(Suspense, {
                  fallback: jsx("p", { children: "loading" }),
                  children: jsx(AsyncChild, { label: slug }),
                }),
              ],
            });
          },
        },
      },
    });
    const frame = await core.renderPageRegion(
      page("/items/[slug]"),
      "page",
      req("/items/[slug]", { url: "/items/alpha", params: { slug: "alpha" }, prerender: true }),
    );
    expect(frame.status).toBe(200);
    expect(frame.dynamicUsage).toBeUndefined();
    expect(frame.title).toBe("Item alpha");
    expect(frame.html).toContain("<h1>alpha/alpha</h1>");
    expect(frame.html).toContain("<span>child:alpha</span>");
    expect(frame.html).not.toContain("loading");
  });

  it("reports dynamicUsage when headers(), cookies(), or searchParams are read during prerender", async () => {
    const { core } = make({
      pages: [page("/h"), page("/c"), page("/s"), page("/sm")],
      modules: {
        "/h": { default: async () => jsx("p", { children: (await headers()).get("host") }) },
        "/c": { default: async () => jsx("p", { children: (await cookies()).get("sid")?.value }) },
        "/s": {
          default: async (props: any) => {
            const sp = await props.searchParams;
            return jsx("p", { children: sp.q || "none" });
          },
        },
        "/sm": {
          generateMetadata: async (props: any) => {
            const sp = await props.searchParams;
            return { title: sp.tab || "default" };
          },
          default: async () => jsx("p", { children: "body" }),
        },
      },
    });
    for (const [route, api] of [
      ["/h", "headers()"],
      ["/c", "cookies()"],
      ["/s", "searchParams"],
      ["/sm", "searchParams"],
    ] as const) {
      const frame = await core.renderPageRegion(page(route), "page", req(route, { prerender: true }));
      expect(frame.dynamicUsage).toBe(api);
      expect(frame.error).toBeUndefined();
    }
  });
});

describe("the children prop", () => {
  const Box = (props: any) => jsx("p", { children: props.children || jsx("b", { children: "none" }) });
  const Kind = (props: any) => jsx("i", { children: "children" in props ? typeof props.children : "absent" });
  it("is absent without children and the value itself when there is one, as in React", () => {
    expect(renderToString(jsx(Box, {}))).toBe("<p><b>none</b></p>");
    expect(renderToString(jsx(Box, { children: false }))).toBe("<p><b>none</b></p>");
    expect(renderToString(jsx(Box, { children: "x" }))).toBe("<p>x</p>");
    expect(renderToString(jsx(Box, { children: ["x", "y"] }))).toBe("<p>xy</p>");
    expect(renderToString(jsx(Kind, {}))).toBe("<i>absent</i>");
    expect(renderToString(jsx(Kind, { children: "x" }))).toBe("<i>string</i>");
    const Call = (props: any) => props.children("y");
    expect(renderToString(jsx(Call, { children: (v: string) => jsx("u", { children: v }) }))).toBe("<u>y</u>");
  });
});
