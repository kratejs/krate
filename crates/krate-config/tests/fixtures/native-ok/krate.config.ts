export default {
  native: {
    appId: "com.example.app", version: "1.2.3", permissions: ["fs", "window"],
    window: { titleBar: "hidden", titleBarOverlay: true, permissions: ["fs:read"] },
    workers: { indexer: { entry: "./workers/index.ts", runtime: "bun" } },
    lean: { imageRatio: 2.5 },
    fileAssociations: [{ ext: ["md"], role: "viewer" }],
  },
};
