# @krate/base-docs-theme

The default docs theme for [Krate](https://github.com/kratejs/krate)'s `docs`
plugin. It renders the stock docs shell as one composable layout: navbar,
sidebar, table of contents, breadcrumbs, prev/next links, social links, a
search dialog, a light/dark toggle and optional "Was this helpful?" feedback.
It is what `create-krate-docs` scaffolds and what krate.js.org uses.

## Install

```bash
npm install @krate/base-docs-theme
```

It needs `@krate/core` (for `docs()`) and `@krate/runtime` in the app. The
package ships TypeScript/TSX sources and CSS; Krate compiles them with your app.

## Use

```ts
// krate.config.ts
import { defineConfig, docs } from '@krate/core';
import { baseDocsTheme } from '@krate/base-docs-theme';

export default defineConfig({
  plugins: [
    docs({
      contentDir: 'src/content/docs',
      theme: baseDocsTheme({
        feedback: { repo: 'owner/repo', label: 'Was this page helpful?' },
      }),
      search: { enabled: true, hotkey: 'mod+k' },
    }),
  ],
});
```

### Theme options

`baseDocsTheme(options)`:

| Option            | Description |
| ----------------- | ----------- |
| `themeStorageKey` | `localStorage` key for the light/dark choice (default `theme`). |
| `copyPage`        | The "Copy page" button, which copies the page as Markdown (default `true`). |
| `feedback`        | `{ repo, discussions?, label? }`. Thumbs up/down open a prefilled GitHub issue (or a discussion when `discussions` is true) on `owner/repo`. |

Search behavior (engine, hotkey, placeholder, result count) is configured on
`docs({ search })`, not on the theme.

## Exports

| Import                                | What it is |
| ------------------------------------- | ---------- |
| `@krate/base-docs-theme`              | `baseDocsTheme()` (also the default export), plus the shell and search exports below and the `activeNavLink`/`normalizeNavPath` helpers. |
| `@krate/base-docs-theme/layout`       | The docs page layout component the plugin renders. |
| `@krate/base-docs-theme/chrome`       | `SidebarNav`, `TOCNav`, `Breadcrumbs`, `PrevNext`, `SocialLinks`. |
| `@krate/base-docs-theme/shell`        | Site chrome for pages outside the docs: `defineSite`, `SiteHeader`, `SiteNav`, `SiteFooter`, `HomeLayout`, `ThemeToggle`, `ThemePrePaint`. |
| `@krate/base-docs-theme/search`       | `DocsSearch`, the search dialog, for pages that are not docs pages. |
| `@krate/base-docs-theme/theme.css`    | The theme stylesheet. |

The shell pieces let a landing page share the docs look:

```tsx
import { ThemePrePaint, ThemeToggle } from '@krate/base-docs-theme/shell';
```

`SiteHeader` shows its nav inline on wide screens. Below 1100px the nav and
social links move into a sheet under the header, opened by a menu button at the
end of the header actions; search (`DocsSearch`) and `ThemeToggle` become
matching 44px icon buttons. The layout lives in `shell.css`, which the shell
imports; the header keeps its `site-navbar*` and `site-nav` class names.

`ThemePrePaint` sets the color mode before first paint to avoid a flash;
`ThemeToggle` switches it. Both take `storageKey` and `defaultTheme`
(`"light"`, `"dark"` or `"system"`).

## Docs

- [Customizing docs](https://krate.js.org/docs/guides/customizing-docs/)
- [Search](https://krate.js.org/docs/features/search/)
- [Theming](https://krate.js.org/docs/guides/theming/)
- [Creating plugins](https://krate.js.org/docs/guides/creating-plugins/)

## License

Apache-2.0
