export default {
  plugins: [
    { name: "sitemap", options: { baseUrl: "https://example.com", changeFreq: "daily", priority: "0.8", exclude: ["/admin/*"], chnageFreq: "x" } },
    { name: "feed", options: { baseUrl: "https://example.com", type: "rss", count: 10, pathPrefix: "/blog", limit: 5 } },
    { name: "feed", options: { count: 1.5 } },
    { name: "feed", options: { count: 1e21 } },
    { name: "sitemap", options: { exclude: "/x" } },
  ],
};
