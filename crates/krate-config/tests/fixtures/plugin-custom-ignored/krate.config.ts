// Only built-in plugins are checked; empty and absent options are skipped.
export default {
  plugins: [
    { name: "my-plugin", options: { anything: 1 } },
    { name: "sitemap" },
    { name: "docs", options: {} },
    { name: "Docs", options: { typo: 1 } },
  ],
};
