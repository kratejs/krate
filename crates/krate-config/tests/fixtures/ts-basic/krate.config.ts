// A typical config with nested blocks and plugin options.
interface Opts { title: string }
const opts: Opts = { title: "Docs <beta> & more" };

export default {
  outDir: "build",
  devServer: { port: 4000, host: "0.0.0.0", proxy: { "/api": "http://localhost:8080", "/a": "http://b" } },
  minify: false,
  site: { url: "https://example.com/docs", name: "Example", htmlAttributes: { lang: "en", "data-x": 3, hidden: true, gone: false } },
  plugins: [
    { name: "sitemap", options: { baseUrl: "https://example.com", ratio: 1.5, big: 1e21, small: 0.000001, tiny: 1e-7, int: 42, neg: -3, nested: { z: 1, a: [true, null, "x y"] } } },
    { name: "docs", order: 10, options: { title: opts.title } },
  ],
  redirects: [{ source: "/old", destination: "/new", permanent: true }, { source: "/blog/:slug", destination: "/posts/:slug", statusCode: 307, has: [{ type: "query", key: "ref" }] }],
  rewrites: [{ source: "/legacy/*", destination: "/docs/:splat" }],
  headers: [{ source: "/assets/*", headers: { "Cache-Control": "max-age=60" } }],
  ssr: { apiRouteWorkers: { "b.js": 2, "a.js": 1 }, timeout: 2000 },
  tailwind: { enabled: true, content: ["src/**/*.tsx"] },
  envPrefix: "NEXT_PUBLIC_",
  trailingSlash: "never",
  images: { breakpoints: [320, 640], remotePatterns: [{ hostname: "*.cdn.com", port: "" }] },
};
