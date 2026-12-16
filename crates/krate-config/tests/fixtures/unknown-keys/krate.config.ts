export default {
  typo: true,
  devServer: { prot: 3000 },
  api: { sidecar: { command: "node", port: 9000, extra: 1 } },
  redirects: [{ source: "/a", destination: "/b", permanent: true, permanant: true }],
  go: { deps: [{ path: "x", verison: "v1" }] },
  checks: { failon: "error", budget: { jss: 1 }, rules: { "a11y/img-alts": "off" } },
  native: { appId: "com.example.app", window: { titleBar: "hidden", titleBarOverlay: { colour: "#fff" } } },
  emitReact: true,
};
