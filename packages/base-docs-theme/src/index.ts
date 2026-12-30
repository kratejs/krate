import { defineDocsTheme } from "@krate/plugin";

export {
  defineSite,
  SiteHeader,
  SiteNav,
  SiteFooter,
  HomeLayout,
  ThemeToggle,
  ThemePrePaint,
} from "./shell";
export type {
  SiteConfig,
  SiteNavLink,
  SiteSocial,
  SiteFooterColumn,
} from "./shell";
export type { DefaultTheme } from "./colormode";
export { activeNavLink, normalizeNavPath } from "./nav";
export type { ActiveNav, ActiveNavLink } from "./nav";
export { DocsSearch, DocsSearchComponent } from "./search";
export type { DocsSearchProps } from "./search";

/**
 * Options for the base docs theme.
 */
export interface BaseDocsThemeOptions {
  /** localStorage key used to persist the light/dark choice (default `theme`). */
  themeStorageKey?: string;
  /** The "Copy page" button, which copies the page as Markdown (default true). */
  copyPage?: boolean;
  readerAssets?: { script: string; style: string; signalExamples?: string[] };
  wordmark?: { light: string; dark: string; label: string; homeLabel?: string };
  /** Give a top-level sidebar section with an index page its own navigation tab. */
  sectionTabs?: { rootLabel: string; sectionLabel: string; slug: string };
  /**
   * "Was this helpful?" feedback. Thumbs up/down open a prefilled GitHub issue
   * (or discussion when `discussions` is true) on the given `owner/repo`.
   */
  feedback?: {
    repo: string;
    discussions?: boolean;
    label?: string;
  };
  /** Forward-compatible escape hatch for future options. */
  [key: string]: unknown;
}

/**
 * The default Krate docs theme. Pass the factory result to the docs plugin:
 *
 * ```ts
 * import { docs } from "@krate/core";
 * import { baseDocsTheme } from "@krate/base-docs-theme";
 *
 * docs({
 *   contentDir: "src/content/docs",
 *   theme: baseDocsTheme(),
 * })
 * ```
 */
export function baseDocsTheme(options: BaseDocsThemeOptions = {}) {
  return defineDocsTheme({
    name: "@krate/base-docs-theme",
    module: new URL("./layout.tsx", import.meta.url).href,
    options,
    titleSlot: true,
  });
}

export default baseDocsTheme;