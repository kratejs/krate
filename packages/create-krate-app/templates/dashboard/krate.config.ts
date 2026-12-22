import { defineConfig } from '@krate/core';

export default defineConfig({
  entry: "src/pages/index.tsx",
  outDir: "dist",
  pagesDir: "src/pages",
  publicDir: "public",
  minify: true,
  sourcemap: false,

  // Page navigations animate with the View Transitions API. Set "off" to turn
  // that off.
  viewTransitions: "auto",

  // A tool behind a sign-in is not meant to be found: search engines are told to
  // stay away (src/pages/_layout.tsx, public/robots.txt), and `krate check`
  // leaves out its rules for them.
  checks: {
    seo: "off",
  },

  devServer: {
    port: 3000,
    open: false,
  },
});
