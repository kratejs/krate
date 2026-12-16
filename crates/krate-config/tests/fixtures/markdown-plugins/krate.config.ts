export default {
  markdown: { plugins: ["./md/one.ts", "./md/two.ts", ""], codeTheme: "nord" },
  plugins: [{ name: "existing", module: "./md/two.ts" }],
};
