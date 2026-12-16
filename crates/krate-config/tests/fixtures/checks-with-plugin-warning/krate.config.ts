// Orders the checks error against plugin warnings: the error wins.
export default {
  plugins: [{ name: "sitemap", options: { typo: 1 } }],
  checks: { failOn: "nope" },
};
