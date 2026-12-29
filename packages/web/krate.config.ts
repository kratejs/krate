import { defineConfig, defineContent, docs, sitemap } from '@krate/core';
import { baseDocsTheme } from '@krate/base-docs-theme';
import { docsSidebar } from './docs-sidebar';

export default defineConfig({
  entry: "src/pages/index.tsx",
  outDir: "dist",
  pagesDir: "src/pages",
  publicDir: "public",
  minify: true,

  viewTransitions: "auto",

  devServer: {
    port: 3000,
    open: false,
  },

  markdown: {
    gfm: true,
    headingAnchors: true,
    admonitions: true,
    codeHighlight: true,
    mermaid: true,
  },

  // Canonical site metadata (supersedes `seo`).
  site: {
    url: "https://krate.js.org",
    name: "Krate",
    icon: "/logo.svg",
    description: "Write React and Next.js. Ship no React. A Rust-based, static-first web framework with SSR, ISR, streaming and PPR per route.",
    image: "https://krate.js.org/og.png",
    titleTemplate: "%s | Krate",
    twitter: "kratejs",
    themeColor: "#0a0a0a",
    locale: "en",
  },

  // `krate native build` packages the docs as a desktop app (offline docs).
  native: {
    appId: "js.krate.docs",
    productName: "Krate Docs",
    version: "0.1.0",
    window: { width: 1180, height: 820, resizable: true },
  },

  // Build-time precompression + deploy adapter for Cloudflare Pages.
  compress: { brotli: true, gzip: true },
  deploy: { target: "cloudflare" },

  redirects: [
    { source: "/docs/guides/contributing/", destination: "/docs/contributing/", permanent: true },
    { source: "/docs/guides/diagrams/", destination: "/docs/core-concepts/markdown/", permanent: true },
  ],

  content: defineContent({
    blog: {
      dir: "src/content/blog",
      schema: {
        title: { type: "string", required: true },
        description: { type: "string", required: true },
        date: { type: "date", required: true },
        author: "string",
        tags: "string[]",
        order: { type: "number", required: true },
        status: { type: "string", enum: ["draft", "published"], default: "draft" },
      },
    },
  }),

  // Per-route budgets calibrated from the current docs output with headroom.
  checks: {
    a11y: "error",
    seo: "error",
    perf: "warning",
    budget: { js: 180, hydration: 90, islandJS: 20, route: 450 },
    failOn: "error",
  },

  plugins: [
    sitemap({ baseUrl: "https://krate.js.org", changeFreq: "daily", priority: "0.8" }),
    { name: "robots", options: { allow: "/" } },
    {
      name: "feed",
      options: {
        baseUrl: "https://krate.js.org",
        title: "Krate Docs",
        description: "Guides and reference for the Krate Rust-based web framework.",
      },
    },
    {
      name: "llms",
      options: {
        baseUrl: "https://krate.js.org",
        contentDir: "src/content/docs",
        title: "Krate",
        description: "Krate is a Rust-based web framework: write React or Krate TSX and ship static HTML with a small hydration runtime, plus SSR, ISR and streaming per route. These are the framework docs.",
      },
    },
    docs({
      contentDir: "src/content/docs",
      title: "Krate Docs",
      theme: baseDocsTheme({
        readerAssets: {
          script: "/docs-reader.js",
          style: "/docs-reader.css",
          signalExamples: ["core-concepts/reactivity", "core-concepts/rendering", "core-concepts/component-tiers"],
        },
        wordmark: { light: "/wordmark-light.svg", dark: "/wordmark-dark.svg", label: "Docs", homeLabel: "Krate home" },
        sectionTabs: { rootLabel: "Web", sectionLabel: "Native", slug: "native" },
        feedback: { repo: "kratejs/krate", label: "Was this page helpful?" },
      }),
      editLink: { pattern: "https://github.com/kratejs/krate/blob/main/packages/web/:path" },
      sidebar: docsSidebar,
      toc: true,
      pagination: true,
      search: {
        enabled: true,
        engine: "pagefind",
        maxResults: 8,
        placeholder: "Search the docs",
        hotkey: "mod+k",
      },
      links: [
        { icon: "lucide:github", url: "https://github.com/kratejs/krate", name: "GitHub" },
      ],
    }),
  ],
});
