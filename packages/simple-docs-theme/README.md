# @krate/simple-docs-theme

A zero-JS docs theme for [Krate](https://github.com/kratejs/krate)'s `docs`
plugin. Its chrome ships no client runtime: the color-theme switch and the
mobile drawer compile to CSS signals, and the sidebar and mobile table of
contents use native `<details>` disclosures and links. It has no client-side
search UI. For the full shell with search, use `@krate/base-docs-theme`.

## Install

```bash
npm install @krate/simple-docs-theme
```

It needs `@krate/core` (for `docs()`) and `@krate/runtime` in the app.

## Use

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

### Options

`simpleDocsTheme(options)`:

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

## Docs

- [Customizing docs](https://krate.js.org/docs/guides/customizing-docs/)
- [CSS signals](https://krate.js.org/docs/core-concepts/css-signals/)
- [Creating plugins](https://krate.js.org/docs/guides/creating-plugins/)

## License

Apache-2.0
