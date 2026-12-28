export default {
  plugins: [
    { name: "llms", options: { baseUrl: "https://example.com", full: false, title: "T", description: "D", contentDir: "c", pathPrefix: "/docs" } },
    { name: "llms", options: { fulll: true, full: "no" } },
    { name: "robots", options: { allow: "/", disallow: "/private", sitemap: "https://example.com/sitemap.xml", rules: [{ userAgent: "*", allow: ["/"], disallow: ["/x"] }] } },
    { name: "robots", options: { rules: [{ userAgent: "*", crawlDelay: 5 }, { agent: "x" }], other: 1 } },
    { name: "robots", options: { rules: "all" } },
  ],
};
