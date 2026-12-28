export default {
  plugins: [
    {
      name: "docs",
      options: {
        contentDir: "src/content/docs",
        title: "Docs",
        layout: "docs",
        theme: { name: "x", anything: 1 },
        sidebar: "none",
        links: [{ icon: "lucide:github", url: "https://example.com", name: "GitHub" }],
        search: { enabled: true, engine: "pagefind", maxResults: 5, placeholder: "Find", hotkey: "/", load: "lazy", pagefind: { excludeSelectors: ["nav"], verbose: false } },
        editLink: { base: "https://example.com/edit", pattern: "https://example.com/:path" },
        lastUpdated: false,
        toc: true,
        breadcrumbs: true,
        pagination: false,
        rootLayout: true,
        defaultTheme: "dark",
        themeScript: false,
      },
    },
  ],
};
