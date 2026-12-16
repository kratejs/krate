export default {
  outDir: "x",
  validate(cfg: { outDir: string }) {
    if (cfg.outDir === "x") throw new Error("outDir must not be x");
  },
};
