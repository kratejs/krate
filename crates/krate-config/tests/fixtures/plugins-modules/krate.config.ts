const here = new URL("./plugins/url-plugin.ts", import.meta.url).href;
export default {
  plugins: [
    { name: "rel", module: "./plugins/rel.ts", order: 5 },
    { name: "url", module: here },
    { name: "themed", options: { theme: { module: "./theme/layout.tsx", name: "t" } } },
    { name: "abs", module: "/opt/plugins/abs.js" },
  ],
};
