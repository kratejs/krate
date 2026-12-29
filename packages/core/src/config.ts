/**
 * Typed configuration helpers for Krate.
 *
 * Use `defineConfig` in `krate.config.ts` to get full type-checking of every
 * supported config key - unknown or misspelled keys will fail to compile.
 *
 * ```ts
 * import { defineConfig, sitemap, docs } from '@krate/core';
 *
 * export default defineConfig({
 *   outDir: "dist",
 *   plugins: [
 *     sitemap({ baseUrl: "https://example.com" }),
 *     docs({ contentDir: "src/content/docs", title: "Docs" }),
 *   ],
 * });
 * ```
 */

import type {
  DocsSearchOptions,
  DocsSidebarItem,
  DocsThemeDescriptor,
  DocsThemeOptions,
} from "@krate/plugin";

export interface LogsConfig {
  /** Save each run's console output to a timestamped log file (default: false). */
  enabled?: boolean;
  /** Log directory, relative to the project root (default: ".krate/logs"). */
  dir?: string;
  /** Log files to keep, oldest removed first (default: 20; negative keeps all). */
  keep?: number;
}

export interface DevServerConfig {
  /** Dev server port (default: 3000). */
  port?: number;
  /** Open the browser on start (default: false). */
  open?: boolean;
  /** Show the dev error overlay (default: true). */
  overlay?: boolean;
  /** Show the dev toolbar (default: true). */
  toolbar?: boolean;
  /** Dev server bind address (default: "127.0.0.1", loopback only). Use "0.0.0.0" to expose on the network. */
  host?: string;
  /** Editor command for the overlay's "open in editor" action (default: "code"). */
  editor?: string;
  /** Proxy matching path prefixes to a backend during dev, e.g. `{ "/api": "http://localhost:8080" }`. */
  proxy?: Record<string, string>;
  /**
   * Mark rendered elements with their JSX source (`data-krate-src`, `data-krate-comp`,
   * `data-krate-dyn`) for visual editors (default: false). `krate dev` only; also on with
   * `KRATE_DEV_SOURCE_LOCATIONS=1`.
   */
  sourceLocations?: boolean;
}

export interface ServerConfig {
  /** Bind address for `krate serve` (default: all interfaces). */
  host?: string;
  /** Listen port for `krate serve` (falls back to devServer.port, then 3000). */
  port?: number;
  /** Request body cap in bytes (default: 1 MiB pages, 25 MiB API). */
  maxBodySize?: number;
  /**
   * Trust X-Forwarded-Proto / X-Forwarded-Host / X-Forwarded-For from a
   * reverse proxy (request URLs, CSRF origin check, client IP). Default false.
   */
  trustProxy?: boolean;
  /**
   * Reverse proxies in front of Krate when trustProxy is on (default 1). The
   * client IP is the X-Forwarded-For entry that many hops from the right.
   */
  trustedProxies?: number;
  /** Graceful shutdown drain period in seconds (default 15). */
  shutdownTimeout?: number;
}

export interface CORSConfig {
  enabled?: boolean;
  /** Allowed origins (default ["*"]). */
  origins?: string[];
  methods?: string[];
  headers?: string[];
  credentials?: boolean;
  /** Preflight cache seconds. */
  maxAge?: number;
}

/** A custom API sidecar that owns some/all `/api/*` routes. */
export interface SidecarConfig {
  /** Supervised mode: command to spawn (e.g. "node", "go", "python"). */
  command?: string;
  args?: string[];
  cwd?: string;
  env?: Record<string, string>;
  /** Port the sidecar listens on (required in supervised mode). */
  port?: number;
  /** Proxy-only mode: base URL of an already-running service. */
  target?: string;
  /** Path prefix owned by the sidecar (default "/api"). */
  prefix?: string;
}

export interface APIConfig {
  sidecar?: SidecarConfig;
}

export interface PluginConfig {
  /** Unique plugin name. Built-ins: "sitemap", "docs". */
  name: string;
  /**
   * Community plugins only. Path (or file:// URL) to a JS plugin module. When
   * using a plugin factory function, this is filled in automatically.
   */
  module?: string;
  /** Execution priority. Lower runs first (default: 50). */
  order?: number;
  /** Per-plugin options, read by the plugin's hooks. */
  options?: object;
}

export interface TailwindConfig {
  enabled?: boolean;
  scanDirs?: string[];
  /** Tailwind-style content globs (takes precedence over scanDirs). */
  content?: string[] | { files: string[] };
  /** Enable the base reset. */
  preflight?: boolean;
  /** Warn on classes that produced no rule. */
  strict?: boolean;
  /** "media" (default) | "class" | "selector". */
  darkMode?: string;
  /** Evaluate tailwind.config in-process instead of static parse. */
  executeConfig?: boolean;
}

export interface CSPConfig {
  enabled?: boolean;
  /** Custom CSP directive string. Empty = auto-generate. */
  directive?: string;
}

export interface MarkdownConfig {
  /** Root directory for relative links/images (default: project root). */
  root?: string;
  gfm?: boolean;
  headingAnchors?: boolean;
  admonitions?: boolean;
  codeHighlight?: boolean;
  /**
   * chroma theme for syntax highlighting. A name applies to both colour modes;
   * `{ light, dark }` picks one per mode. Defaults to
   * `{ light: "github", dark: "krate-dark" }`.
   */
  codeTheme?: string | { light?: string; dark?: string };
  math?: boolean;
  /** Render ```` ```mermaid ```` code blocks as diagrams (loads Mermaid from a CDN). */
  mermaid?: boolean;
  /**
   * JS modules that transform rendered markdown HTML (see `defineMarkdownPlugin`
   * in `@krate/plugin`). Each runs on the AfterMarkdownParse hook.
   */
  plugins?: string[];
}

export interface HighlightConfig {
  /**
   * Languages to load for code highlighted in the browser or at request time when
   * the language is not known at build time (a variable `lang`, or a
   * `krateHighlight()` call). A literal `lang` on a dynamic `<Code>` is found
   * automatically.
   */
  languages?: string[];
}

/** "opon" runs code inside the server; "quickjs" is its old name. */
export type RuntimeName = "opon" | "quickjs" | "node" | "bun" | "deno";

/** Shared cache store (`cache`). */
export interface CacheConfig {
  /**
   * "memory" (default), "redis", or the path or package of a module that
   * default-exports a cache adapter factory.
   */
  adapter?: string;
  /** Store address, e.g. `process.env.REDIS_URL`. */
  url?: string;
  /** Environment variable that holds the URL at run time. */
  urlEnv?: string;
  /** Key namespace. Default "krate:". */
  prefix?: string;
  /** Bound on one cache call in ms. Default 250. */
  timeoutMs?: number;
  /** How long ISR entries stay in the store. Default 7 days. */
  ttlSeconds?: number;
  /** Passed to a custom adapter factory. */
  options?: Record<string, unknown>;
}

export interface SSRConfig {
  /** @deprecated Does nothing since Krate 0.7. */
  rendererPort?: number;
  timeout?: number;
  maxCacheSize?: number;
  /**
   * Memory budget of each process's in-memory render and data caches, in MB.
   * Rendered pages get half, PPR regions and the data cache a quarter each.
   * Least-recently-used entries are evicted to stay under it. Default 64.
   */
  cacheMemory?: number;
  /** @deprecated Does nothing since Krate 0.7. Set --max-old-space-size in NODE_OPTIONS. */
  nodeHeapLimit?: number;
  /**
   * What runs the middleware: "node" (default), "bun" or "deno" in a process
   * of their own, or "opon" inside the server, which then needs no Node.
   */
  middlewareRuntime?: RuntimeName;
  /**
   * What runs JavaScript API routes: "node" (default), "bun" or "deno" in a
   * process of their own, or "opon" inside the server, which then needs no
   * Node. A route with `export const runtime = "nodejs"` still runs in Node.
   * "scriptc" (experimental) compiles the routes it accepts into a native
   * server in `krate build`; the others run in Node.
   */
  apiRuntime?: RuntimeName | "scriptc";
  /** With `apiRuntime: "scriptc"`, fail the build when a route cannot be compiled. */
  scriptcStrict?: boolean;
  /**
   * What renders pages per request and runs server actions: "node" (default),
   * "bun" or "deno" in a process of their own, or "opon" inside the server.
   */
  ssrRuntime?: RuntimeName;
  /**
   * How many processes a Node, Bun or Deno server runs, or the most engines
   * of "opon"; the largest of this, `nodeWorkers` and `rendererWorkers` counts.
   * Module state is kept in each. Default: one process, or one engine per
   * processor, at most 8.
   */
  apiWorkers?: number;
  /** Dedicated embedded pools keyed by compiled route file, e.g. { "stream.js": 5 }. */
  apiRouteWorkers?: Record<string, number>;
  /** Run every API request in a fresh VM (no shared module state). Default false. */
  apiIsolation?: boolean;
  /**
   * Node worker processes the API sidecar (node/bun/deno runtimes) forks to
   * use more than one CPU. Default 1 (one process; each worker holds its own
   * copy of the routes and their dependencies).
   */
  nodeWorkers?: number;
  /** SSR renderer processes (node cluster). Default 1. Caches are per worker. */
  rendererWorkers?: number;
  /** Force ALL pages to render in streaming SSR mode (Suspense-based). */
  streaming?: boolean;
}

/**
 * A has or missing item: the rule applies when every `has` item matches and no
 * `missing` item does. Without `value` the field only has to be present (and
 * is captured under the key's name); with `value` it must match the regex as a
 * whole. `host` takes no key.
 */
export interface RouteCondition {
  type: "query" | "header" | "cookie" | "host";
  key?: string;
  value?: string;
}

export interface RedirectConfig {
  /** Next.js path syntax (`/x/:slug`, `/x/:path*`, `/x/:id(\\d+)`) or `/x/*` with `:splat`. */
  source: string;
  destination: string;
  /** true = 301, false = 302 (default). */
  permanent?: boolean;
  /** 301, 302, 303, 307 or 308; wins over `permanent`. */
  statusCode?: 301 | 302 | 303 | 307 | 308;
  has?: RouteCondition[];
  missing?: RouteCondition[];
  /**
   * false matches `source` and sends `destination` exactly as written, outside
   * the base path. Default true: both live under the base path.
   */
  basePath?: boolean;
}

export interface RewriteConfig {
  source: string;
  destination: string;
  has?: RouteCondition[];
  missing?: RouteCondition[];
}

export interface SEOConfig {
  baseUrl?: string;
  siteName?: string;
  description?: string;
  image?: string;
  /** Title template applied to page titles, e.g. `"%s | Krate"`. */
  titleTemplate?: string;
  /** Default `twitter:site` handle (leading @ optional). */
  twitter?: string;
  /** `<meta name="theme-color">` value. */
  themeColor?: string;
  /** Default `<html lang>` / og:locale, e.g. "en" or "en-US". */
  locale?: string;
  /** Favicon URL, written as `<link rel="icon">` on pages that set no icon. */
  icon?: string;
}

/**
 * Canonical site metadata. Supersedes `seo` (kept as an alias); values here win
 * per field. The sitemap/feed/llms/robots plugins inherit all of it.
 */
export interface SiteConfig {
  url?: string;
  name?: string;
  description?: string;
  image?: string;
  titleTemplate?: string;
  twitter?: string;
  themeColor?: string;
  locale?: string;
  /**
   * Favicon, written as `<link rel="icon">` on every page that sets no icon
   * of its own, e.g. `"/favicon.svg"`. Without it no icon link is emitted; a
   * `public/favicon.ico` is found by browsers without one.
   */
  icon?: string;
  /**
   * Attributes set on every page's `<html>` element, e.g. `{ class: "dark" }`.
   * A string or number writes `name="value"`, `true` a bare attribute; `false`
   * and `null` drop it. A page or layout refines them with `<html>` inside
   * `<Head>`.
   */
  htmlAttributes?: Record<string, string | number | boolean | null>;
  /** Attributes set on every page's `<body>` element; see `htmlAttributes`. */
  bodyAttributes?: Record<string, string | number | boolean | null>;
}

export interface RobotsConfig {
  allow?: string;
  disallow?: string;
  sitemap?: string;
}

export interface HeadScript {
  /** External script URL. */
  src?: string;
  /** Inline script body (mutually exclusive with src). */
  content?: string;
  type?: string;
  async?: boolean;
  defer?: boolean;
  /** Emit `type="module"`. */
  module?: boolean;
  /** Extra attributes (e.g. `data-domain`). */
  attrs?: Record<string, string>;
}

export interface HeadMeta {
  name?: string;
  property?: string;
  httpEquiv?: string;
  charset?: string;
  content?: string;
}

export interface HeadLink {
  rel: string;
  href: string;
  as?: string;
  type?: string;
  crossOrigin?: string;
  media?: string;
  sizes?: string;
}

/** Site-wide <head> injection. Also accepts the array form `string[]`. */
export interface HeadConfig {
  meta?: HeadMeta[];
  links?: HeadLink[];
  scripts?: HeadScript[];
  /** Raw HTML injected verbatim (trusted config only). */
  raw?: string[];
}

/**
 * Security response-header overrides for `krate serve` and `krate dev`. Empty keeps the default;
 * `"off"` (or "none"/"false") disables the header.
 */
export interface SecurityConfig {
  /** Toggle `X-Content-Type-Options: nosniff` (default on). */
  contentTypeOptions?: boolean;
  /** `X-Frame-Options` (default "DENY"). */
  frameOptions?: string;
  /** `Referrer-Policy` (default "strict-origin-when-cross-origin"). */
  referrerPolicy?: string;
  /** `Permissions-Policy`. */
  permissionsPolicy?: string;
  /** `Strict-Transport-Security` (default sent for https base URLs). */
  hsts?: string;
}

/** Custom response headers for paths matching `source` (`krate serve` only). */
export interface HeaderRule {
  /** Exact path, prefix wildcard ("/assets/*"), path glob, or Next.js syntax ("/:path*"). */
  source: string;
  /** Header name to value, or Next.js' `[{ key, value }]` array (order kept, the last repeated key wins). */
  headers: Record<string, string> | Array<{ key: string; value: string }>;
  has?: RouteCondition[];
  missing?: RouteCondition[];
}

/** Allowlist entry for remote <Image> sources. */
export interface ImageRemotePattern {
  hostname: string;
  pathname?: string;
  /** "https" or "http"; unset allows either. */
  protocol?: "http" | "https";
  /** Exact port ("" means no explicit port); unset allows any. */
  port?: string;
  /** Exact query string including the leading "?"; unset allows any. */
  search?: string;
}

/** Responsive-image pipeline config used by <Image>. */
export interface ImagesConfig {
  /** Generated responsive widths (ascending). */
  breakpoints?: number[];
  /** Base encode quality (1-100, default 82). */
  quality?: number;
  /** Default `sizes` attribute. */
  sizes?: string;
  /** Blur-up placeholder (default true). */
  placeholder?: boolean;
  /** Output formats: "webp" and/or "original" (default both). */
  formats?: ("webp" | "original")[];
  /** Emit the original image with no processing. */
  unoptimized?: boolean;
  /** Remote hosts allowed for <Image src>. */
  remotePatterns?: ImageRemotePattern[];
}

/** Main window settings for the native target. */
export interface NativeWindowConfig {
  /** Default 1280. */
  width?: number;
  /** Default 800. */
  height?: number;
  /** Default true. */
  resizable?: boolean;
  /** Default "native". */
  titleBar?: "native" | "hidden" | "none";
  /** Transparent window and webview background; the page paints what the user sees. */
  transparent?: boolean;
  /** Windows 11 22H2+ system backdrop behind a transparent page. Ignored elsewhere. */
  backdrop?: "none" | "mica" | "micaAlt" | "acrylic";
  /** macOS vibrancy material behind a transparent page. Ignored elsewhere. */
  vibrancy?:
    | "titlebar"
    | "selection"
    | "menu"
    | "popover"
    | "sidebar"
    | "headerView"
    | "sheet"
    | "windowBackground"
    | "hudWindow"
    | "fullScreenUI"
    | "tooltip"
    | "contentBackground"
    | "underWindowBackground"
    | "underPageBackground";
  /**
   * Windows: the OS caption buttons over a hidden title bar. `true` uses the
   * defaults; colors are `#rgb`, `#rrggbb` or `#rrggbbaa`, `height` is the
   * height of the area in pixels (default 32). Needs `titleBar: "hidden"`.
   */
  titleBarOverlay?: boolean | { color?: string; symbolColor?: string; height?: number };
  /** macOS: where the traffic lights sit on a hidden title bar. */
  trafficLightPosition?: { x: number; y: number };
  /** macOS: windows with the same identifier tab together. */
  tabbingIdentifier?: string;
  tabbingMode?: "auto" | "preferred" | "disallowed";
  /**
   * Keep the app running with no window open (tray apps). Closing the last
   * window then releases its webview instead of quitting; `window.show()` or a
   * tray click brings it back on the same route. Default false.
   */
  keepAlive?: boolean;
  /**
   * What a right click in the webview does. "default" keeps the engine's menu;
   * "none" shows nothing; "custom" shows nothing and reports the click, so the
   * page or host code can answer with its own menu (`menu.onContextMenu` in
   * `@krate/app`). Per window or view, `menu.setContextMenu` overrides it.
   * Default "default".
   */
  contextMenu?: "default" | "none" | "custom";
}

/** Runtime for TypeScript host code in the native target. */
export interface NativeHostConfig {
  /** Default "opon"; "quickjs" is its old name. "scriptc" needs `experimental.scriptc`. */
  runtime?: "opon" | "quickjs" | "node" | "bun" | "deno" | "scriptc";
  /** Pinned runtime version for node, bun and deno. */
  version?: string;
  /** Ship the runtime inside the app. Default true. */
  bundle?: boolean;
  /** Heap limit of the embedded engine in MiB. Default 64 (balanced), 32 (minimal), 256 (performance). */
  memoryMB?: number;
  /** Packages that run in a different runtime than the main host runtime. */
  islands?: Record<string, "node" | "bun" | "deno" | "opon" | "quickjs">;
}

/** The `native` block: desktop target settings (`krate native`). Experimental. */
/** Permission names of the native SDK (packages/native/sdk/permission). */
export type NativePermission =
  | "os:info"
  | "kv"
  | "db"
  | "fs"
  | "fs:read"
  | "os:secrets"
  | "os:secrets.read"
  | "shell:openExternal"
  | "net"
  | "window"
  | "app"
  | "menu"
  | "dialog"
  | "notify"
  | "clipboard"
  | "clipboard:read"
  | "tray"
  | "shortcut"
  | "media"
  | "media:manage"
  | "location"
  | "share"
  | "page"
  | "downloads"
  | "updater"
  | "cookies"
  | "remote"
  | "remote:intercept"
  | "remote:network"
  | `plugin:${string}.${string}`;

export interface NativeConfig {
  /** Reverse-DNS id, e.g. "com.acme.app". */
  appId?: string;
  productName?: string;
  /** Semantic version, e.g. "1.0.0". */
  version?: string;
  /** Default: all three. */
  platforms?: Array<"windows" | "macos" | "linux">;
  /** Path of the source icon image. */
  icons?: string;
  window?: NativeWindowConfig;
  /**
   * SDK permissions the app's UI gets. Empty or omitted means os:info, kv, db,
   * window, app, menu, dialog, notify and clipboard. Written to app.json.
   */
  permissions?: NativePermission[];
  /** Custom URL schemes the app registers (without "://"). */
  deepLinks?: string[];
  host?: NativeHostConfig;
  experimental?: { scriptc?: boolean };
  release?: {
    /** Default "auto". */
    compile?: "auto" | "always" | "never";
    /** Profile for profile-guided optimization. */
    pgo?: string;
  };
  bundle?: {
    macos?: {
      category?: string;
      /** Menu-bar-only app: `LSUIElement` in Info.plist, no dock icon (a running app can show it again). */
      agent?: boolean;
      /** Package arm64 and x86_64 code in one .app (same as --arch universal). */
      universal?: boolean;
      /** The Mac App Store variant (krate native package --target mas). */
      mas?: {
        /** Apple developer team id, ten capital letters and digits. */
        teamId?: string;
        /** Mac App Store .provisionprofile, relative to the project. Do not commit it. */
        provisioningProfile?: string;
        /** Extra entitlements plist merged into the generated sandbox entitlements. */
        entitlements?: string;
        /** Network entitlements. Default ["client"]. */
        network?: Array<"client" | "server">;
        /** Access to files the user picks. Default "read-write". */
        files?: "read-write" | "read-only" | "none";
      };
    };
    windows?: {
      publisher?: string;
      installer?: "msix" | "nsis";
      /**
       * What the NSIS installer does when the Microsoft WebView2 Runtime is
       * missing: "download" (default) fetches Microsoft's Evergreen
       * bootstrapper, "embed" ships it in the installer, "fixed" ships a
       * Fixed Version runtime folder next to the app, "none" leaves it to the
       * app (which shows a message box with the download link).
       */
      webview2?: "download" | "embed" | "fixed" | "none";
      /**
       * For "embed" the MicrosoftEdgeWebview2Setup.exe, for "fixed" the
       * extracted runtime folder; relative to the project. Microsoft's files,
       * not part of Krate: do not commit them.
       */
      webview2Path?: string;
      /** Partner Center identity for the Microsoft Store variant (--format msix-store). */
      store?: {
        /** Package/Identity/Name, such as "12345Acme.AcmeNotes". */
        identityName?: string;
        /** Package/Identity/Publisher, such as "CN=01234567-89AB-CDEF-0123-456789ABCDEF". */
        publisherId?: string;
        /** Package/Properties/PublisherDisplayName. */
        publisherDisplayName?: string;
      };
    };
    linux?: {
      formats?: Array<"deb" | "rpm" | "appimage" | "flatpak" | "snap">;
      /** One-line description (AppStream and snap summary). */
      summary?: string;
      /** Long description, plain text. */
      description?: string;
      /** SPDX license expression, or "LicenseRef-proprietary". */
      license?: string;
      homepage?: string;
      flatpak?: {
        /** Default "org.gnome.Platform". */
        runtime?: string;
        /** Runtime branch, default "48". */
        runtimeVersion?: string;
        /** Extra finish-args such as "--filesystem=xdg-documents". */
        finishArgs?: string[];
      };
      snap?: {
        grade?: "stable" | "devel";
        confinement?: "strict" | "classic" | "devmode";
        /** Extra plugs beyond the ones derived from the app's permissions. */
        plugs?: string[];
      };
    };
  };
  /** In-app updates. The required URL may contain `{target}` and `{channel}`. */
  updater?: {
    url: string;
    publicKey: string;
    /** Feed channel. Defaults to "stable". */
    channel?: string;
    /** Starts allowed before rollback. Defaults to one. */
    maxStarts?: number;
    /** Seconds to confirm each start. Defaults to 60. */
    healthTimeout?: number;
    /** "auto" confirms after page load. "app" waits for updater.markHealthy(). */
    confirm?: "auto" | "app";
  };
  /**
   * Native plugins: a directory with a krate-plugin.json ("./native-plugins/hello"),
   * an npm package that ships one ("@acme/krate-sqlite") or a Go module
   * ("go:github.com/acme/krate-sqlite@v1.2.0"). The app then runs under a per-app
   * shell built with the Go toolchain.
   */
  plugins?: string[];
  /**
   * What draws the pages: `"webview"` (default), the system webview, or
   * `"native"`, the experimental renderer that needs no webview. No release
   * contains that renderer yet, so an app that asks for it does not start.
   */
  renderer?: "webview" | "native";
  /**
   * The window of the native renderer: `"cpu"` (default), a plain window
   * presented on the CPU, or `"gpui"`, a GPUI window. Only used with
   * `renderer: "native"`.
   */
  rendererWindow?: "cpu" | "gpui";
  /**
   * How the page scripts run with `renderer: "native"`. With `compile`,
   * `krate native build` turns them into a library with the Rust toolchain of
   * the machine.
   */
  scripts?: {
    /**
     * `"never"` (default) runs them on the script engine. `"auto"` compiles
     * them, and falls back to the engine when Rust or a linker is missing.
     * `"always"` makes that an error.
     */
    compile?: "never" | "auto" | "always";
    /**
     * In KiB (default 256). A larger script that at most one page in ten can
     * reach stays on the engine, with the pages that use it.
     */
    maxSize?: number;
    /** By script name without its hash, such as `search`. */
    overrides?: Record<string, "engine" | "compiled">;
  };
  /**
   * Memory profile of the webview and host. "balanced" (default) trims what
   * the app does not use; "minimal" trims harder and turns the JS JIT off
   * in the web process (slower); "performance" keeps the engine defaults.
   */
  memory?: "balanced" | "minimal" | "performance";
  /**
   * Explicit overrides for the webview features detected from the UI code.
   * A detected feature is on unless set to false here; true forces it on.
   */
  features?: {
    media?: boolean;
    webaudio?: boolean;
    webgl?: boolean;
    webrtc?: boolean;
    spellcheck?: boolean;
  };
  /**
   * What happens to the page's camera, microphone, screen capture and
   * location requests. Each policy is "prompt" (default, a native dialog),
   * "allow" or "deny". A request also needs "media" (or "location") in the
   * window's permissions, and the operating system's consent.
   */
  media?: {
    camera?: "prompt" | "allow" | "deny";
    microphone?: "prompt" | "allow" | "deny";
    screen?: "prompt" | "allow" | "deny";
    location?: "prompt" | "allow" | "deny";
    notifications?: "prompt" | "allow" | "deny";
    clipboardRead?: "prompt" | "allow" | "deny";
    /** Keep the answers of the native prompt. Default true. */
    remember?: boolean;
    /**
     * The sentences macOS shows in its consent prompts (Info.plist usage
     * descriptions). Missing ones for a feature the UI uses are reported as KR7290.
     */
    usage?: { camera?: string; microphone?: string; location?: string; screenCapture?: string };
  };
  /**
   * "auto" keeps View Transitions in a native build. Default off, whatever the
   * top-level viewTransitions says: a cross-document transition aborts the
   * WebKitGTK web process in software-rendered setups.
   */
  viewTransitions?: "auto";
  /** Thresholds for the lean-page checks of `krate native check` (KR7270 to KR7275). */
  lean?: {
    /** KiB above which an inlined data: URL is reported. Default 16. */
    dataUriKb?: number;
    /** How many times larger than its rendered size an image may be. Default 2. */
    imageRatio?: number;
    /** Items a list may render without a windowing component. Default 100. */
    listItems?: number;
    /** Diagnostic codes to silence, for example ["KR7272"]. */
    ignore?: string[];
  };
  /**
   * Keeps the webview's developer tools (the web inspector) on in a release
   * build. They are always on in `krate native dev` and off in a release build
   * otherwise. Open them with F12 or Ctrl+Shift+I (Cmd+Option+I on macOS).
   */
  debug?: boolean;
  /** File types the app opens (document types, MSIX/NSIS associations, MimeType entries). */
  fileAssociations?: NativeFileAssociation[];
  /**
   * Background worker processes by name, started from pages and host code
   * with @krate/app/worker.
   */
  workers?: Record<string, NativeWorker>;
  /** Unpacked browser extension directories packaged with the app. */
  extensions?: string[];
  /**
   * Remote debugging endpoint (CDP on WebView2, the WebKit inspector
   * elsewhere). Runs in `krate native dev` and in builds with `debug`.
   */
  automation?: { port?: number };
}

/** One file type a native app opens. */
export interface NativeFileAssociation {
  /** Extensions without the dot: ["md", "markdown"]. */
  ext: string[];
  /** Display name. Default "<EXT> file". */
  name?: string;
  /** Media type. Default application/x-<app>-<first extension>. */
  mime?: string;
  /** Default "editor". */
  role?: "editor" | "viewer";
  /** PNG icon for files of this type. Default: the app icon. */
  icon?: string;
}

/** A native background worker: set one of `entry`, `go` or `exec`. */
export interface NativeWorker {
  /** TypeScript or JavaScript module run on `runtime`. */
  entry?: string;
  /** Go main package, such as "./cmd/indexer". */
  go?: string;
  /** Prebuilt executable that serves the host child protocol. */
  exec?: string;
  /** Runtime for `entry`. Default "node". */
  runtime?: "node" | "bun" | "deno";
  args?: string[];
  /** A subset of the app's permissions. Empty means none. */
  permissions?: NativePermission[];
  /** Restart policy. Default: never restart. */
  restart?: {
    policy?: "never" | "onFailure" | "always";
    /** Restarts in a row allowed. Default 5. */
    max?: number;
    /** Delay before the first restart in ms. Default 200. */
    backoffMs?: number;
  };
  /** Start one instance when the app starts. */
  autostart?: boolean;
}

/** Deploy adapter selection + options for `krate deploy`. */
export interface DeployConfig {
  /**
   * The adapter. `"node"` writes a standalone server (`.krate/server/server.mjs`),
   * `"docker"` adds a Dockerfile around it.
   */
  target?: "netlify" | "vercel" | "cloudflare" | "gh-pages" | "docker" | "node";
  /** Adapter-specific options (e.g. vercel: cleanUrls, trailingSlash). */
  options?: Record<string, string>;
  /**
   * Cloudflare only: a module whose exports are merged into the generated
   * Worker (`scheduled`, `queue`, `email`, Durable Object classes). Defaults
   * to `src/cloudflare.ts` (or .js, .mjs, .mts) when it exists.
   */
  worker?: string;
  /** Options for the cloudflare target only. */
  cloudflare?: {
    /**
     * Store cacheable SSR responses in `caches.default`: GET pages whose
     * response is a 200 with `public` or a positive `max-age`/`s-maxage` in
     * `Cache-Control`, no `Set-Cookie`, and a request without credentials.
     */
    cache?: boolean;
  };
}

/** One user-agent group in a robots.txt (`robots({ rules: [...] })`). */
export interface RobotsRule {
  /** User-agent token (default "*"). */
  userAgent?: string;
  /** Paths to allow. */
  allow?: string[];
  /** Paths to disallow. */
  disallow?: string[];
}

/** Options for the built-in robots plugin. */
export interface RobotsPluginOptions {
  /** Allow a single path (default "/"). */
  allow?: string;
  /** Disallow a single path. */
  disallow?: string;
  /** Sitemap URL (defaults to `<site.url>/sitemap.xml`). */
  sitemap?: string;
  /** Multi user-agent groups (advanced). Overrides allow/disallow. */
  rules?: RobotsRule[];
}

/** Options for the built-in llms plugin (`llms.txt` / `llms-full.txt`). */
export interface LLMsPluginOptions {
  /** Falls back to `site.url` / `seo.baseUrl`. */
  baseUrl?: string;
  /** Docs content directory (defaults to the docs plugin's `contentDir`). */
  contentDir?: string;
  /** Title (falls back to the docs title or `site.name`). */
  title?: string;
  /** Description (falls back to `site.description`). */
  description?: string;
  /** URL prefix docs are mounted under (default "/docs"). */
  pathPrefix?: string;
  /** Emit `llms-full.txt` (concatenated page text). Default: true. */
  full?: boolean;
}

export interface DocsPluginOptions {
  /** Directory of markdown/mdx docs, relative to project root. */
  contentDir?: string;
  /** Site title shown in the docs layout. */
  title?: string;
  /**
   * Path to a layout component, relative to project root. The layout receives
   * a single {@link DocsLayoutProps} object and owns the docs chrome (navbar,
   * sidebar, TOC, breadcrumbs, prev/next, social links).
   */
  layout?: string;
  /**
   * Docs theme - the component every generated docs page is rendered through.
   * Like {@link layout}: a root-relative file path (`./` or `/`) or an npm
   * package name (a docs theme installed from a registry) - or a theme
   * descriptor returned by a theme factory (bare object). `theme` and
   * `layout` are aliases: set only one unless both resolve to the same
   * component.
   */
  theme?: DocsThemeDescriptor<DocsThemeOptions> | string;
  /** Custom sidebar override ("auto", "none", an explicit tree, or a JSON file). */
  sidebar?: DocsSidebarItem[] | "auto" | "none" | { from: "file"; file?: string };
  /** Social links rendered in the docs layout. */
  links?: { icon?: string; url?: string }[];
  /** Search bar configuration (docfind WASM search). */
  search?: DocsSearchOptions;
  /**
   * Base URL for "Edit this page" links (e.g. a GitHub blob URL). The per-page
   * frontmatter `editUrl` key overrides it.
   */
  editLinkBase?: string;
  /**
   * "Edit this page" link config. `pattern` supports `:path` (source path
   * relative to the project root), e.g.
   * `"https://github.com/org/repo/edit/main/:path"`.
   */
  editLink?: { base?: string; pattern?: string };
  /** Show the table of contents (default true). */
  toc?: boolean;
  /** Show breadcrumbs (default true). */
  breadcrumbs?: boolean;
  /** Show prev/next links (default true). */
  pagination?: boolean;
  /** Fill "last updated" from git history (default true). */
  lastUpdated?: boolean;
  /**
   * Wrap every generated docs page in the app's root layout
   * (`pagesDir/_layout.*`), so its fonts, global CSS and `<html>`/`<body>`
   * attributes apply. Route-group and nested layouts do not apply. Default
   * false: the docs theme owns the whole shell. The theme must then render
   * its shell as a plain element (no `<html>`, `<body>` or document title
   * chrome of its own).
   */
  rootLayout?: boolean;
  /**
   * Colour mode used when none is stored: `"light"`, `"dark"` or `"system"`
   * (default, follows `prefers-color-scheme`).
   */
  defaultTheme?: "light" | "dark" | "system";
  /**
   * Inject the pre-paint script that sets `data-theme` on `<html>` before
   * first paint (default true). Set false for a theme or root layout that
   * manages the colour mode itself.
   */
  themeScript?: boolean;
  /**
   * Write the Markdown of each page as `<page>/index.md`, for the "Copy page"
   * button and for tools that read Markdown (default true). Pages behind
   * `auth.protect` get no file.
   */
  pageMarkdown?: boolean;
}

export type {
  DocsHeadTag,
  DocsHero,
  DocsLayoutProps,
  DocsSearchOptions,
  DocsSidebarItem,
  DocsThemeDescriptor,
  DocsThemeOptions,
} from "@krate/plugin";

export interface SitemapPluginOptions {
  /** e.g. "https://example.com" (falls back to `seo.baseUrl`). */
  baseUrl: string;
  /** always|hourly|daily|weekly|monthly|yearly|never (default: weekly). */
  changeFreq?: string;
  /** 0.0 - 1.0 (default: "0.5"). */
  priority?: string;
}

/**
 * Build-time precompression (`.br`/`.gz` siblings). Both encodings are on by
 * default for production builds; set one to `false` to turn it off.
 */
export interface CompressConfig {
  /** Write `.br` siblings (brotli level 11). Default `true`. */
  brotli?: boolean;
  /** Write `.gz` siblings. Default `true`. */
  gzip?: boolean;
}

/** Browser compatibility output mode. */
export interface CompatConfig {
  mode?: "modern" | "legacy" | "hybrid";
  /** Hybrid only: emit a legacy document chosen by User-Agent. */
  userAgent?: boolean;
}

/** CSS/JS dead-code elimination. */
export interface DceConfig {
  css?: boolean;
  js?: boolean;
  aggressive?: boolean;
}

/** Web-font preload + font-display. */
export interface FontsConfig {
  preload?: boolean;
  display?: string;
  /** Fonts preloaded per page. Default 4. */
  preloadLimit?: number;
}

export interface GoDep {
  path: string;
  version: string;
}
export interface GoReplace {
  from: string;
  to: string;
}
export interface GoExclude {
  path: string;
  version: string;
}

/** Unified Go module hosting API routes + Go components. */
export interface GoConfig {
  enabled?: boolean;
  module?: string;
  deps?: GoDep[];
  replaces?: GoReplace[];
  exclude?: GoExclude[];
  tidy?: boolean;
  componentDirs?: string[];
  apiDirs?: string[];
  apiEnabled?: boolean;
}

/** Legacy Go API sidecar config (superseded by `go`). */
export interface GoAPIConfig {
  enabled?: boolean;
  module?: string;
  deps?: GoDep[];
  replaces?: GoReplace[];
  tidy?: boolean;
}

/** The full, type-checked Krate configuration surface. */
export type AuthProviderId = string;

export interface AuthProviderConfig {
  id: AuthProviderId;
  type?: "oauth" | "oidc" | "credentials" | "email" | "passkey";
  name?: string;
  enabled?: boolean;
  options?: Record<string, unknown>;
}

export interface AuthSessionConfig {
  strategy?: "jwt" | "database";
  maxAge?: number;
  updateAge?: number;
}

export interface AuthPagesConfig {
  signIn?: string;
  signOut?: string;
  error?: string;
  verifyRequest?: string;
  newUser?: string;
  twoFactor?: string;
}

export interface AuthCookiesConfig {
  prefix?: string;
  secure?: boolean;
  sameSite?: "lax" | "strict" | "none";
  domain?: string;
}

export interface AuthAdapterConfig {
  dialect?: "sqlite" | "postgres" | "mysql";
  tables?: Partial<
    Record<"users" | "accounts" | "sessions" | "verificationTokens" | "authenticators" | "twoFactors", string>
  >;
}

export interface AuthTwoFactorConfig {
  enabled?: boolean;
  required?: boolean;
  issuer?: string;
  digits?: 6 | 7 | 8;
  period?: number;
  algorithm?: "SHA1" | "SHA256" | "SHA512";
  window?: number;
  backupCodes?: number;
}

export interface AuthPasskeysConfig {
  enabled?: boolean;
  allowSignUp?: boolean;
  rpName?: string;
  rpId?: string;
  origins?: string[];
  userVerification?: "required" | "preferred" | "discouraged";
  residentKey?: "required" | "preferred" | "discouraged";
  attestation?: "none" | "indirect" | "direct" | "enterprise";
  timeout?: number;
  /** Signature algorithms to offer and accept, in preference order. Defaults to ES256, EdDSA, RS256. */
  algorithms?: Array<"ES256" | "EdDSA" | "RS256" | "ML-DSA-44" | "ML-DSA-65" | "ML-DSA-87">;
}

export interface AuthProtectRule {
  source: string;
  roles?: string[];
  redirect?: string;
  status?: 401 | 403 | 404;
}

export interface AuthRateLimitConfig {
  enabled?: boolean;
  max?: number;
  window?: number;
}

export interface AuthRedirectsConfig {
  signedIn?: string;
  signedOut?: string;
  allowed?: string[];
}

export interface AuthConfig {
  enabled?: boolean;
  basePath?: string;
  trustHost?: boolean;
  debug?: boolean;
  providers?: AuthProviderConfig[];
  session?: AuthSessionConfig;
  pages?: AuthPagesConfig;
  cookies?: AuthCookiesConfig;
  adapter?: AuthAdapterConfig;
  twoFactor?: AuthTwoFactorConfig;
  passkeys?: AuthPasskeysConfig;
  protect?: AuthProtectRule[];
  rateLimit?: AuthRateLimitConfig;
  redirects?: AuthRedirectsConfig;
  linking?: { automatic?: boolean };
}

export interface KrateConfig {
  entry?: string;
  outDir?: string;
  /** Merge one or more base configs (paths or packages) underneath this one. */
  extends?: string | string[];
  pagesDir?: string;
  publicDir?: string;
  minify?: boolean;
  minifyHTML?: boolean;
  /** Index explicitly public static page bodies with Pagefind and JSON. */
  search?: boolean;
  minifyCSS?: boolean;
  minifyJS?: boolean;
  sourcemap?: boolean;
  /**
   * Write the hydration code of imported client components (layouts, theme
   * and library components) to shared, content-hashed chunks that every page
   * reuses, instead of into each page script. Default true; dev builds and
   * sourcemap builds keep it per page.
   */
  sharedChunks?: boolean;
  /** @deprecated React-to-krate transpilation is always enabled; accepted but ignored. */
  emitReact?: boolean;
  /**
   * URL path prefix the whole site is served under (e.g. "/docs"). Empty =
   * root. Used for emitted asset URLs and the SPA router.
   */
  basePath?: string;
  /**
   * Client-side SPA router (link interception, prefetch, history navigation).
   * Default true. Set false to keep full-page navigation and omit the router
   * from the shared runtime.
   */
  spa?: boolean;
  /** The shared browser runtime chunk. */
  clientRuntime?: {
    /**
     * `"auto"` (default): production builds define on `window` only the
     * runtime exports the site's code references. `"all"` defines every
     * export, for scripts the build cannot see (injected at runtime, or
     * third-party code calling Krate globals).
     */
    exports?: "auto" | "all";
  };
  /**
   * View Transitions API integration. `true`/`"auto"` (default) enables
   * same-document SPA morphs and the cross-document `@view-transition` rule;
   * `false`/`"off"` disables it.
   */
  viewTransitions?: boolean | "auto" | "off";
  /**
   * Default link prefetch. `"intent"` (default) prefetches on hover, focus and
   * touch; `"viewport"` also prefetches links scrolling into view (max 5 per
   * page). `<Link prefetch>` overrides it. Skipped under Save-Data and 2g.
   */
  prefetch?: "intent" | "viewport";
  /**
   * Page URL form, honoured by `krate serve`/`start` and the node, vercel,
   * netlify and cloudflare targets. `"always"` (default) redirects `/x` to
   * `/x/`, `"never"` redirects `/x/` to `/x`, `"ignore"` serves both without a
   * redirect.
   */
  trailingSlash?: "always" | "never" | "ignore";
  /**
   * Partial prerendering: cache dynamic regions on non-ISR pages with
   * stale-while-revalidate. `true` uses the default window; an object sets it.
   * Only enable for regions that do NOT depend on per-request cookies/sessions.
   */
  ppr?: boolean | { revalidate?: number };
  /**
   * Multi-language docs. Locales live in subdirectories of the docs content dir
   * (`src/content/docs/<locale>/...`); the default locale is unprefixed
   * (`/docs/...`) and others are path-prefixed (`/fr/docs/...`).
   */
  i18n?: {
    defaultLocale?: string;
    locales?: string[];
    /** Display label per locale, e.g. { fr: "Francais" }. */
    localeLabels?: Record<string, string>;
    routing?: "prefix";
  };
  /**
   * Versioned docs. Versions live in subdirectories
   * (`src/content/docs/<version>/...`); the current version is unprefixed.
   */
  versions?: {
    current?: string;
    versions?: string[];
    /** Display label per version, e.g. { v2: "Latest" }. */
    labels?: Record<string, string>;
    banner?: boolean;
  };
  devServer?: DevServerConfig;
  /** Save console output of each run to <dir>/<timestamp>.log. */
  logs?: LogsConfig;
  /**
   * Show a one-line "new krate version available" notice, checked at most once
   * a day (default: true). Always off when CI is set or stderr is not a terminal.
   */
  updateNotifier?: boolean;
  server?: ServerConfig;
  cors?: CORSConfig;
  api?: APIConfig;
  plugins?: PluginConfig[];
  tailwind?: TailwindConfig;
  csp?: CSPConfig;
  markdown?: MarkdownConfig;
  /** Code highlighted after the build: in the browser and at request time. */
  highlight?: HighlightConfig;
  runtime?: "node" | "bun" | "deno";
  ssr?: SSRConfig;
  redirects?: RedirectConfig[];
  rewrites?: RewriteConfig[];
  seo?: SEOConfig;
  /** Canonical site metadata (supersedes `seo`). */
  site?: SiteConfig;
  robots?: RobotsConfig;
  /** Site-wide <head> injection (meta/links/scripts/raw). */
  head?: HeadConfig | string[];
  /** Security response-header overrides (`krate serve`). */
  security?: SecurityConfig;
  /** Custom response headers by path (`krate serve`). */
  headers?: HeaderRule[];
  /** Responsive-image pipeline (<Image>). */
  images?: ImagesConfig;
  /** Deploy adapter + options (`krate deploy`). */
  deploy?: DeployConfig;
  auth?: AuthConfig;
  /** Build-time precompression (on by default for production builds). */
  compress?: CompressConfig;
  /** Browser compatibility output mode. */
  compat?: CompatConfig;
  /** CSS/JS dead-code elimination. */
  dce?: DceConfig;
  /** Web-font handling. */
  fonts?: FontsConfig;
  /** Unified Go module (API routes + components). */
  go?: GoConfig;
  /** Legacy Go API config (superseded by `go`). */
  goApi?: GoAPIConfig;
  serverComponents?: string[];
  runtimeComponents?: string[];
  serverDirs?: string[];
  runtimeDirs?: string[];
  /**
   * Native target: functions (names or file paths) that are host code and run
   * in the native process, not the webview. See `@host`.
   */
  hostFunctions?: string[];
  /** Native target: every module in these directories is host code. */
  hostDirs?: string[];
  /**
   * Extra directories stylesheets may `@import` and `url()` from, beyond the
   * project root, node_modules and the enclosing monorepo workspace root.
   * Relative to the project root, or absolute.
   */
  cssImportRoots?: string[];
  /** Desktop target settings (`krate native`). Experimental. */
  native?: NativeConfig;
  pathAliases?: Record<string, string[]>;
  tsBaseDir?: string;

  /**
   * Output mode. Default (`undefined`) allows request-time rendering
   * (SSR/ISR/streaming and dynamic route fallbacks). `"static"` produces a
   * fully static build: dynamic routes render only the params returned by
   * `generateStaticParams`, unknown params 404, and SSR/ISR/streaming are
   * disabled. A page can opt back in with `export const dynamicParams = true`.
   */
  output?: "static";

  /**
   * Compiler-enforced quality gates. When configured, `krate build` runs the
   * rules and fails on findings at or above `failOn`; `krate check` runs the
   * same rules on an existing build. Categories run by default only when a
   * `checks` object is present.
   */
  checks?: ChecksConfig;

  /**
   * Typed content collections. Either a plain object or `defineContent({...})`:
   *
   * ```ts
   * export default defineConfig({
   *   content: defineContent({
   *     blog: { dir: "src/content/blog", schema: { title: "string" } },
   *   }),
   * });
   * ```
   */
  content?: ContentConfig;

  /**
   * Shared cache store for ISR pages and `cache()` entries. Default: process
   * memory.
   */
  cache?: CacheConfig;
  /** Islands that run on real React instead of Preact. */
  react?: {
    /**
     * npm packages that need real react and react-dom (React reconciler
     * libraries such as @react-three/fiber or react-konva).
     */
    islands?: string[];
  };
  /**
   * npm packages server bundles load from node_modules at run time instead of
   * bundling (like Next's serverExternalPackages).
   */
  serverExternalPackages?: string[];
  /**
   * Route key (or "*") to globs of project files copied into the node deploy
   * output next to server.mjs, for files import tracing cannot see.
   */
  outputFileTracingIncludes?: Record<string, string[]>;
  /** Directory the node deploy output mirrors (the monorepo root). */
  outputFileTracingRoot?: string;
  /** Directory the .env files are read from. Default: the project root. */
  envDir?: string;
  /**
   * Prefixes of environment variables inlined into client code. Default
   * "KRATE_PUBLIC_". Each must end in "_".
   */
  envPrefix?: string | string[];

  /** Optional validation function called at build time with the loaded config. */
  validate?: (config: KrateConfig) => void | Promise<void>;
}

/** Context passed to a function-form `defineConfig`. */
export interface ConfigContext {
  /** Current command: "build" | "dev" | "serve" | ... */
  command: string;
  /** Resolved mode (production/development/custom). */
  mode: string;
  /** True when mode is development or the command is dev. */
  isDev: boolean;
}

/**
 * Identity helper that gives `krate.config.ts` full type-checking. Unknown
 * config keys become compile errors. Accepts either the config object or a
 * function invoked with the build {@link ConfigContext} (e.g. to vary settings
 * per mode).
 *
 * ```ts
 * export default defineConfig(({ isDev }) => ({
 *   seo: { baseUrl: isDev ? "http://localhost:3000" : "https://example.com" },
 * }));
 * ```
 */
export function defineConfig(config: KrateConfig): KrateConfig;
export function defineConfig(config: (env: ConfigContext) => KrateConfig): (env: ConfigContext) => KrateConfig;
export function defineConfig(config: KrateConfig | ((env: ConfigContext) => KrateConfig)) {
  return config;
}

export interface FeedPluginOptions {
  /** e.g. "https://example.com" (falls back to `seo.baseUrl`). */
  baseUrl?: string;
  /** Docs content directory (defaults to the docs plugin's `contentDir`). */
  contentDir?: string;
  /** Feed title (defaults to the docs title or `seo.siteName`). */
  title?: string;
  /** Feed description (defaults to `seo.description`). */
  description?: string;
  /** Feed language (default "en"). */
  language?: string;
  /** Which feeds to emit: "rss" | "atom" | "json" | "all" (default "all"). */
  type?: "rss" | "atom" | "json" | "all";
  /** Maximum number of items (default 20). */
  count?: number;
  /** URL prefix docs are mounted under (default "/docs"). */
  pathPrefix?: string;
}

/**
 * Built-in sitemap plugin. Generates `sitemap.xml` after the build.
 */
export function sitemap(options: SitemapPluginOptions): PluginConfig {
  return { name: "sitemap", options };
}

/**
 * Built-in feed plugin. Generates `feed.xml` (RSS), `atom.xml`, and
 * `feed.json` from the docs content, and adds `<link rel="alternate">` feed
 * discovery plus JSON-LD structured data to docs pages.
 */
export function feed(options: FeedPluginOptions = {}): PluginConfig {
  return { name: "feed", options };
}

/**
 * Built-in docs plugin. Generates documentation pages from a markdown/mdx
 * content directory.
 */
export function docs(options: DocsPluginOptions = {}): PluginConfig {
  return { name: "docs", order: 10, options };
}

/**
 * Built-in robots plugin. Generates `robots.txt` after the build. Options
 * override the top-level `robots` config block; both fall back to `site.url`
 * for the sitemap line.
 */
export function robots(options: RobotsPluginOptions = {}): PluginConfig {
  return { name: "robots", options };
}

/**
 * Built-in llms plugin. Generates `llms.txt` + `llms-full.txt` for LLM
 * consumption from the docs content.
 */
export function llms(options: LLMsPluginOptions = {}): PluginConfig {
  return { name: "llms", options };
}

// Content collections

/** Shorthand field types accepted in a collection schema. */
export type ContentFieldType =
  | "string"
  | "number"
  | "boolean"
  | "string[]"
  | "number[]"
  | "date";

/** Object form of a schema field. */
export interface ContentField {
  type: ContentFieldType;
  /** Require the field to be present in frontmatter (default: false). */
  required?: boolean;
  /** Restrict a string field to these values. */
  enum?: string[];
  /** Value used when frontmatter omits the field. */
  default?: unknown;
}

/** One field: a shorthand type string or a {@link ContentField} object. */
export type ContentFieldSpec = ContentFieldType | ContentField;

/** A single content collection. */
export interface ContentCollection {
  /** Directory containing the collection's markdown/mdx entries, relative to
   * the project root (default: `src/content/<name>`). */
  dir?: string;
  /** Frontmatter schema; each key maps to a field spec. */
  schema?: Record<string, ContentFieldSpec>;
}

/** The shape passed to {@link defineContent}. */
export type ContentConfig = Record<string, ContentCollection>;

/**
 * Define typed content collections. Optional identity helper - you can also
 * pass a plain object to `defineConfig({ content: {...} })`; it exists purely
 * for type-checking and editor assistance.
 *
 * Krate validates each entry's frontmatter against the schema at build time and
 * generates typed declarations (`.krate/types/content.d.ts`).
 *
 * ```ts
 * import { defineConfig, defineContent } from "@krate/core";
 *
 * export default defineConfig({
 *   content: defineContent({
 *     blog: {
 *       dir: "src/content/blog",
 *       schema: {
 *         title: "string",
 *         order: { type: "number", required: true },
 *         tags: "string[]",
 *       },
 *     },
 *   }),
 * });
 * ```
 */
export function defineContent(config: ContentConfig): ContentConfig {
  return config;
}

// Quality gates (checks)

/** Severity for a check rule or category. `false` disables it. */
export type CheckSeverity = "error" | "warning" | "off" | boolean;

/** Built-in check rule IDs. */
export type CheckRuleId =
  | "a11y/img-alt"
  | "a11y/heading-order"
  | "a11y/accessible-name"
  | "a11y/duplicate-id"
  | "a11y/landmark"
  | "a11y/form-label"
  | "a11y/tabindex"
  | "a11y/aria-role"
  | "a11y/color-contrast"
  | "a11y/broken-anchor"
  | "seo/title"
  | "seo/description"
  | "seo/canonical"
  | "seo/og"
  | "seo/og-image"
  | "seo/lang"
  | "seo/broken-link"
  | "seo/duplicate-meta"
  | "perf/js-budget"
  | "perf/image-dims";

export interface ChecksConfig {
  /** Master switch (default: true when `checks` is present). */
  enabled?: boolean;
  /** Accessibility rules. `false` turns the category off. */
  a11y?: CheckSeverity;
  /** SEO rules. */
  seo?: CheckSeverity;
  /** Performance-budget rules. */
  perf?: CheckSeverity;
  /** Per-rule severity overrides, keyed by rule ID. */
  rules?: Partial<Record<CheckRuleId, CheckSeverity>>;
  /** Rule IDs to suppress entirely. */
  ignore?: CheckRuleId[];
  /** Per-route budgets. `js` is the client-JS budget in kilobytes. */
  budget?: { js?: number };
  /** Minimum severity that fails `krate check` / the build (default "error"). */
  failOn?: "error" | "warning";
  /**
   * Paths (relative to the project root) to JS/TS modules that export a custom
   * `check(page, krate)` rule. Runs in the embedded runtime.
   */
  custom?: string[];
}
