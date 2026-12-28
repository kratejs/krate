export default {
  extends: ["./presets/base", "./presets/extra.json"],
  plugins: [{ name: "docs", options: { title: "child" } }, { name: "child-only", module: "./plugins/child.ts" }],
  redirects: [{ source: "/c", destination: "/d", permanent: false }],
  devServer: { port: 3333 },
};
