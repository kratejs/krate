export default {
  plugins: [{ name: "docs", options: { title: "base" } }, { name: "sitemap", module: "./local-plugin.ts" }],
  redirects: [{ source: "/a", destination: "/b", permanent: true }],
  devServer: { port: 1111, open: true },
  markdown: { plugins: ["./md-plugin.ts"] },
};
