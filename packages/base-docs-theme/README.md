# <img src="https://krate.js.org/logo.svg" width="28" height="28" align="absmiddle" alt=""> @krate/base-docs-theme

The default theme for docs sites: the one krate.js.org uses.

[![npm](https://img.shields.io/npm/v/@krate/base-docs-theme?color=c2410c&label=npm)](https://www.npmjs.com/package/@krate/base-docs-theme) [![License](https://img.shields.io/badge/license-Apache--2.0-57606a)](https://github.com/kratejs/krate/blob/main/LICENSE)

[Customizing docs](https://krate.js.org/docs/guides/customizing-docs/) · [Search](https://krate.js.org/docs/features/search/) · [Theming](https://krate.js.org/docs/guides/theming/)

## Install

```sh
npm create krate-docs@latest my-docs     # a new docs site has it already
npm install @krate/base-docs-theme
```

## Example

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

You get a navbar, sidebar, table of contents, breadcrumbs, previous and next links, search, a light and
dark mode, and optional "Was this helpful?" feedback.

## Options

| Option            | Description |
| ----------------- | ----------- |
| `themeStorageKey` | `localStorage` key for the light/dark choice (default `theme`). |
| `copyPage`        | The "Copy page" button, which copies the page as Markdown (default `true`). |
| `feedback`        | `{ repo, discussions?, label? }`. Thumbs up/down open a prefilled GitHub issue (or a discussion when `discussions` is true) on `owner/repo`. |

Search is set up in `docs({ search })`, not here.

## Exports

| Import                                | What it is |
| ------------------------------------- | ---------- |
| `@krate/base-docs-theme`              | `baseDocsTheme()` (also the default export), plus the shell and search exports below and the `activeNavLink`/`normalizeNavPath` helpers. |
| `@krate/base-docs-theme/layout`       | The docs page layout component the plugin renders. |
| `@krate/base-docs-theme/chrome`       | `SidebarNav`, `TOCNav`, `Breadcrumbs`, `PrevNext`, `SocialLinks`. |
| `@krate/base-docs-theme/shell`        | Site chrome for pages outside the docs: `defineSite`, `SiteHeader`, `SiteNav`, `SiteFooter`, `HomeLayout`, `ThemeToggle`, `ThemePrePaint`. |
| `@krate/base-docs-theme/search`       | `DocsSearch`, the search dialog, for pages that are not docs pages. |
| `@krate/base-docs-theme/theme.css`    | The theme stylesheet. |

<details>
<summary><b>Using the header and theme switch on other pages</b></summary>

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

</details>

---

Part of [Krate](https://github.com/kratejs/krate): write React and Next.js, ship no React.
[Docs](https://krate.js.org/docs/) · [Issues](https://github.com/kratejs/krate/issues) · [Changelog](https://github.com/kratejs/krate/blob/main/CHANGELOG.md)
