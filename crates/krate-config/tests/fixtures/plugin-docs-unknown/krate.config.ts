export default {
  plugins: [
    {
      name: "docs",
      options: {
        tittle: "Docs",
        search: { enabled: true, engnie: "x", pagefind: { verbos: true } },
        links: [{ icon: "a", url: "b", colour: "red" }, { icon: "c", url: "d" }],
        editLink: { base: "x", extra: 1 },
        theme: { anything: "goes" },
      },
    },
  ],
};
