# <img src="https://krate.js.org/logo.svg" width="28" height="28" align="absmiddle" alt=""> @krate/simple-docs-theme

A docs theme that sends no JavaScript to the browser.

[![npm](https://img.shields.io/npm/v/@krate/simple-docs-theme?color=c2410c&label=npm)](https://www.npmjs.com/package/@krate/simple-docs-theme) [![License](https://img.shields.io/badge/license-Apache--2.0-57606a)](https://github.com/kratejs/krate/blob/main/LICENSE)

[Customizing docs](https://krate.js.org/docs/guides/customizing-docs/) · [CSS signals](https://krate.js.org/docs/core-concepts/css-signals/)

## Install

```sh
npm install @krate/simple-docs-theme
```

## Example

```ts
// krate.config.ts
import { defineConfig, docs } from '@krate/core';
import { simpleDocsTheme } from '@krate/simple-docs-theme';

export default defineConfig({
  plugins: [
    docs({
      contentDir: 'src/content/docs',
      theme: simpleDocsTheme({ searchHref: '/search/' }),
      search: { enabled: false },
    }),
  ],
});
```

The theme switch and the mobile menu work with CSS alone. It has no search box: for that, use
[`@krate/base-docs-theme`](https://www.npmjs.com/package/@krate/base-docs-theme).

## Options

| Option        | Description |
| ------------- | ----------- |
| `searchHref`  | URL of a search page or external search UI. A search link shows in the header only when this is set. |
| `copyPage`    | The "Copy page" button, which copies the page as Markdown (default `true`). |
| `feedback`    | `{ repo, discussions?, label? }`. "Was this helpful?" links that open a prefilled GitHub issue (or discussion) on `owner/repo`. |
| `editLabel`   | Text of the edit link (default `Edit this page`). The link itself appears when the docs plugin has an `editLink`. |

## Exports

| Import                                 | What it is |
| -------------------------------------- | ---------- |
| `@krate/simple-docs-theme`             | `simpleDocsTheme()` (also the default export) and the `SimpleDocsThemeOptions` type. |
| `@krate/simple-docs-theme/layout`      | The docs page layout component. |
| `@krate/simple-docs-theme/chrome`      | `SidebarNav`, `TOCNav`, `TOCAside`, `Breadcrumbs`, `PrevNext`, `SocialLinks`, `ThemeSwitch`. |
| `@krate/simple-docs-theme/theme.css`   | The theme stylesheet. |

---

Part of [Krate](https://github.com/kratejs/krate): write React and Next.js, ship no React.
[Docs](https://krate.js.org/docs/) · [Issues](https://github.com/kratejs/krate/issues) · [Changelog](https://github.com/kratejs/krate/blob/main/CHANGELOG.md)
