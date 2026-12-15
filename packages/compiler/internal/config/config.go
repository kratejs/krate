package config

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"net/url"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"sync"

	"github.com/kratejs/krate/packages/compiler/internal/markdown"
	"github.com/kratejs/krate/packages/compiler/internal/routesource"
)

// Default request body caps (bytes). API requests may be larger than page
// form/middleware payloads.
const (
	defaultMaxBodyBytes    int64 = 1 << 20  // 1 MiB
	defaultMaxAPIBodyBytes int64 = 25 << 20 // 25 MiB
)

type DevServer struct {
	Port int  `json:"port"`
	Open bool `json:"open"`
	// QR prints a QR code for the network URL (`krate dev --qr`). It is a
	// command line option only, not a config key.
	QR bool `json:"-"`
	// REPL turns on the terminal shortcuts (`krate dev --repl`). Command line
	// only, not a config key.
	REPL bool `json:"-"`
	// PortFixed is set by `krate dev --port`: a busy port is an error instead
	// of moving to the next free one. Command line only, not a config key.
	PortFixed bool `json:"-"`
	// Overlay toggles the dev error overlay (default true). A pointer so an
	// explicit `false` is distinguishable from "unset".
	Overlay *bool `json:"overlay,omitempty"`
	// Toolbar toggles the dev toolbar (default true).
	Toolbar *bool `json:"toolbar,omitempty"`
	// Host is the dev server bind address. Empty means loopback only
	// (127.0.0.1), so the dev endpoints are not reachable from the network.
	// Set "0.0.0.0" (or a LAN address) to expose the dev server deliberately.
	Host string `json:"host,omitempty"`
	// Editor is the command used by the overlay's "open in editor" action
	// (default "code", i.e. VS Code). May include flags, e.g. "code -g".
	Editor string `json:"editor,omitempty"`
	// Proxy forwards matching path prefixes to a backend during dev, e.g.
	// { "/api": "http://localhost:8080" }.
	Proxy map[string]string `json:"proxy,omitempty"`
	// SourceLocations makes `krate dev` mark rendered elements with their JSX
	// source (data-krate-src, data-krate-comp, data-krate-dyn) for visual
	// editors. Off by default; KRATE_DEV_SOURCE_LOCATIONS=1 also turns it on.
	// Never applies to `krate build`, `krate serve` or native builds.
	SourceLocations bool `json:"sourceLocations,omitempty"`
}

// DefaultLogsDir is where run logs go when logs.dir is unset, relative to the
// project root.
const DefaultLogsDir = ".krate/logs"

// DefaultLogsKeep is how many run logs are kept when logs.keep is unset.
const DefaultLogsKeep = 20

// LogsConfig saves a copy of each `krate` run's console output to
// <dir>/<timestamp>.log. It is off unless enabled.
type LogsConfig struct {
	Enabled bool `json:"enabled,omitempty"`
	// Dir is the log directory, relative to the project root (default
	// ".krate/logs"). It must stay inside the project.
	Dir string `json:"dir,omitempty"`
	// Keep is how many log files to keep, oldest removed first (default 20).
	// A negative value keeps every file.
	Keep int `json:"keep,omitempty"`
}

// KeepCount returns the number of log files to keep; -1 means all of them.
func (l LogsConfig) KeepCount() int {
	switch {
	case l.Keep < 0:
		return -1
	case l.Keep == 0:
		return DefaultLogsKeep
	}
	return l.Keep
}

// LogsPath returns the absolute log directory for a project root, or an error
// when logs.dir points outside the project.
func (l LogsConfig) LogsPath(root string) (string, error) {
	dir := l.Dir
	if dir == "" {
		dir = DefaultLogsDir
	}
	abs := dir
	if !filepath.IsAbs(abs) {
		abs = filepath.Join(root, abs)
	}
	abs = filepath.Clean(abs)
	rel, err := filepath.Rel(root, abs)
	if err != nil || rel == "." || rel == ".." || strings.HasPrefix(rel, ".."+string(filepath.Separator)) {
		return "", fmt.Errorf("logs.dir %q must be a directory inside the project", l.Dir)
	}
	return abs, nil
}

// UpdateNotifierEnabled reports whether the update notifier may run (default on).
func (c *Config) UpdateNotifierEnabled() bool { return c.UpdateCheck == nil || *c.UpdateCheck }

// OverlayEnabled reports whether the dev error overlay is enabled (default on).
func (d DevServer) OverlayEnabled() bool { return d.Overlay == nil || *d.Overlay }

// ToolbarEnabled reports whether the dev toolbar is enabled (default on).
func (d DevServer) ToolbarEnabled() bool { return d.Toolbar == nil || *d.Toolbar }

// ServerConfig holds production/preview (`krate serve`) server settings. When
// Port is 0, Serve falls back to DevServer.Port (then 3000) for compatibility
// with projects that only configure devServer.
type ServerConfig struct {
	// Host is the bind address (default "" = all interfaces).
	Host string `json:"host,omitempty"`
	// Port is the listen port. 0 falls back to devServer.port (then 3000).
	Port int `json:"port,omitempty"`
	// MaxBodySize caps request bodies in bytes. 0 uses defaults (1 MiB for
	// pages/middleware, larger for API routes).
	MaxBodySize int64 `json:"maxBodySize,omitempty"`
	// TrustProxy makes the server honor X-Forwarded-Proto, X-Forwarded-Host and
	// X-Forwarded-For (request URLs, CSRF origin checks, client IPs). Enable it
	// only behind a proxy that sets or strips those headers.
	TrustProxy bool `json:"trustProxy,omitempty"`
	// TrustProxySet records that the project set trustProxy at all, true or
	// false: the serverless targets use what their platform guarantees when it
	// is unset and follow the value when it is set.
	TrustProxySet bool `json:"-"`
	// TrustedProxies is how many reverse proxies sit in front of Krate when
	// TrustProxy is on (default 1). The client address is the X-Forwarded-For
	// entry that many hops from the right, so entries a client puts at the front
	// of the header never count.
	TrustedProxies int `json:"trustedProxies,omitempty"`
	// ShutdownTimeout is the graceful-shutdown drain period in seconds
	// (default 15). In-flight requests get this long to finish after SIGTERM.
	ShutdownTimeout int `json:"shutdownTimeout,omitempty"`
}

// CORSConfig configures cross-origin resource sharing headers. Disabled by
// default (the framework serves same-origin by default).
type CORSConfig struct {
	Enabled     bool     `json:"enabled,omitempty"`
	Origins     []string `json:"origins,omitempty"` // default ["*"]
	Methods     []string `json:"methods,omitempty"`
	Headers     []string `json:"headers,omitempty"`
	Credentials bool     `json:"credentials,omitempty"`
	MaxAge      int      `json:"maxAge,omitempty"` // seconds
}

// SidecarConfig is a custom API sidecar: a user-provided HTTP service that owns
// some or all `/api/*` routes. In supervised mode, Command (+Args/Port) starts
// and manages the process; in proxy-only mode, Target points at an
// already-running service. Requests are always forwarded first; a 404 falls
// through to Krate's built-in Go/TS/QuickJS API handlers, so the sidecar can own
// exactly the routes it wants (including dynamic segments like /users/[id]) with
// no route declaration needed.
type SidecarConfig struct {
	// Command starts a supervised sidecar process (e.g. "node", "go", "python").
	// When set, Krate launches and stops it with the server.
	Command string            `json:"command,omitempty"`
	Args    []string          `json:"args,omitempty"`
	Cwd     string            `json:"cwd,omitempty"`
	Env     map[string]string `json:"env,omitempty"`
	// Port the sidecar listens on. Required in supervised mode; with Target
	// empty it also defines the proxy target (http://127.0.0.1:<port>).
	Port int `json:"port,omitempty"`
	// Target is a base URL for proxy-only mode, e.g. "http://localhost:8080".
	Target string `json:"target,omitempty"`
	// Prefix is the path prefix the sidecar owns (default "/api"). Requests
	// under it are forwarded first.
	Prefix string `json:"prefix,omitempty"`
}

// APIConfig groups API-related configuration.
type APIConfig struct {
	Sidecar *SidecarConfig `json:"sidecar,omitempty"`
}

// PluginConfig represents a plugin entry from the krate config file.
// For built-in plugins, only Name is needed (matches Go-side init() registration).
// For community plugins, Module points to a JavaScript or TypeScript module
// (.js/.mjs/.cjs/.ts/.tsx) that is bundled (esbuild transpiles the TS) and
// executed inside the embedded QuickJS runtime. The module must
// export a default object { name, order, hooks: { BeforeBuild(ctx, options,
// krate) {...}, ... } } or a factory function (options) => that object.
// Order controls execution priority (lower runs first, default 50).
type PluginConfig struct {
	Name    string                 `json:"name"`
	Module  string                 `json:"module"`
	Order   int                    `json:"order,omitempty"`
	Options map[string]interface{} `json:"options,omitempty"`
}

type TailwindCfg struct {
	// Enabled turns on Tailwind. When the config does not set it, a project
	// stylesheet with a Tailwind directive (`@import "tailwindcss"`) turns it
	// on, as in Tailwind v4 (see EnabledSet).
	Enabled bool `json:"enabled,omitempty"`
	// EnabledSet records that the config set Enabled itself, so an explicit
	// `enabled: false` is kept even when a stylesheet imports Tailwind.
	EnabledSet bool     `json:"-"`
	ScanDirs   []string `json:"scanDirs,omitempty"`
	// Content is the Tailwind-style content glob list; when set it takes
	// precedence over ScanDirs.
	Content []string `json:"content,omitempty"`
	// Preflight enables the Tailwind base reset. It defaults to true to match
	// Tailwind; set it to false to opt out.
	Preflight bool `json:"preflight,omitempty"`
	// PreflightSet records that the config set Preflight itself, which then
	// wins over what the project's stylesheets select.
	PreflightSet bool `json:"-"`
	// Strict reports classes that produced no rule as build warnings.
	Strict bool `json:"strict,omitempty"`
	// DarkMode is "media" (default), "class", or "selector".
	DarkMode string `json:"darkMode,omitempty"`
	// ExecuteConfig evaluates tailwind.config in-process instead of static parse.
	ExecuteConfig bool `json:"executeConfig,omitempty"`
}

// UnmarshalJSON decodes the tailwind config and records whether it set
// enabled. Fields the JSON leaves out keep their current values.
func (t *TailwindCfg) UnmarshalJSON(data []byte) error {
	type plain TailwindCfg
	if err := json.Unmarshal(data, (*plain)(t)); err != nil {
		return err
	}
	var keys map[string]json.RawMessage
	if json.Unmarshal(data, &keys) == nil {
		if v, ok := keys["enabled"]; ok && string(bytes.TrimSpace(v)) != "null" {
			t.EnabledSet = true
		}
		if v, ok := keys["preflight"]; ok && string(bytes.TrimSpace(v)) != "null" {
			t.PreflightSet = true
		}
	}
	return nil
}

// HighlightConfig configures code highlighting that happens after the build:
// in the browser, for code that changes at run time, and at request time.
// Code known at build time is always highlighted by the compiler.
type HighlightConfig struct {
	// Languages are loaded for highlighting when the language of a snippet is
	// not known at build time (a variable lang, or a highlight() call). A
	// literal lang on a dynamic <Code> is found automatically.
	Languages StringList `json:"languages,omitempty"`
}

type CSPConfig struct {
	Enabled   bool   `json:"enabled,omitempty"`
	Directive string `json:"directive,omitempty"` // custom CSP directive string; empty = auto-generate
}

// CacheConfig selects where request-time caches live. The default keeps the ISR
// page cache, the data cache and the region caches in each process's memory.
// With a shared adapter, instances behind a load balancer serve and invalidate
// the same pages (see the caching guide).
type CacheConfig struct {
	// Adapter is "memory" (default), "redis", or the path or package name of a
	// module that default-exports a cache adapter factory.
	Adapter string `json:"adapter,omitempty"`
	// URL is the store's address (redis://[user:password@]host:6379/0, or
	// rediss:// for TLS). Read it from the environment in krate.config.ts:
	// `url: process.env.REDIS_URL`.
	URL string `json:"url,omitempty"`
	// URLEnv names the environment variable that holds the URL at run time. A
	// deployed bundle never contains the URL itself; it reads this variable (or
	// KRATE_CACHE_URL).
	URLEnv string `json:"urlEnv,omitempty"`
	// Prefix namespaces the keys, so several apps can share one store.
	// Default "krate:".
	Prefix string `json:"prefix,omitempty"`
	// TimeoutMs bounds one cache call; a slower store counts as down and the
	// page is rendered instead. Default 250.
	TimeoutMs int `json:"timeoutMs,omitempty"`
	// TTLSeconds is how long ISR entries stay in the shared store. Default 7 days.
	TTLSeconds int `json:"ttlSeconds,omitempty"`
	// Options are passed to a custom adapter factory.
	Options map[string]any `json:"options,omitempty"`
}

// Shared reports whether the config selects a store other than process memory.
func (c CacheConfig) Shared() bool {
	return c.Adapter != "" && c.Adapter != "memory"
}

// ReactConfig controls the islands that run on real React instead of Preact.
type ReactConfig struct {
	// Islands lists npm packages that must run on real react and react-dom
	// (libraries built on a React reconciler: @react-three/fiber, react-konva,
	// and anything built on them). A module that imports one becomes a
	// client-rendered island bundled with React. Packages that depend on
	// react-reconciler, @react-three/fiber or react-konva are detected
	// without being listed.
	Islands []string `json:"islands,omitempty"`
}

type SSRConfig struct {
	// RendererPort is the port for the Node.js SSR renderer server.
	// If 0, defaults to DevServer.Port + 10 (dev) or 3100 (prod).
	RendererPort int `json:"rendererPort,omitempty"`
	// Timeout is the max time (ms) to wait for a page to render server-side.
	// Default: 5000ms.
	Timeout int `json:"timeout,omitempty"`
	// MaxCacheSize is the max number of ISR pages to keep in memory cache.
	// Default: 512.
	MaxCacheSize int `json:"maxCacheSize,omitempty"`
	// CacheMemory is the memory budget of each process's in-memory render and
	// data caches, in MB: rendered pages get half, PPR regions and the data
	// cache a quarter each. Default 64.
	CacheMemory int `json:"cacheMemory,omitempty"`
	// NodeHeapLimit caps the V8 old-generation heap of each Node process the
	// server starts (SSR renderer and API sidecar workers), in MB. 0 (the
	// default) derives it from the container's memory limit when there is
	// one; -1 leaves V8's default.
	NodeHeapLimit int `json:"nodeHeapLimit,omitempty"`
	// MiddlewareRuntime controls which runtime executes middleware.ts.
	// "quickjs" (default) = embedded, "node"/"bun"/"deno" = sidecar.
	MiddlewareRuntime string `json:"middlewareRuntime,omitempty"`
	// APIRuntime controls which runtime executes API routes.
	// "quickjs" (default) = embedded, "node"/"bun"/"deno" = sidecar.
	// "scriptc" (experimental, production only) compiles the TypeScript routes
	// that scriptc accepts into one native executable; the rest stay on the
	// embedded runtime. krate dev always uses the embedded runtime.
	APIRuntime string `json:"apiRuntime,omitempty"`
	// ScriptcStrict makes a route that scriptc cannot compile (apiRuntime
	// "scriptc") fail the build instead of falling back to the embedded
	// runtime with a warning.
	ScriptcStrict bool `json:"scriptcStrict,omitempty"`
	// APIWorkers is the size of the embedded QuickJS API worker pool. The pool
	// runs that many requests concurrently and reuses VMs, so module state
	// persists across requests (Node/Next semantics). Default: 1, because the
	// embedded VM's allocator is serialized process-wide, so more VMs add
	// contention rather than throughput. Ignored when APIIsolation is set.
	APIWorkers int `json:"apiWorkers,omitempty"`
	// APIRouteWorkers assigns separate pools to compiled API route files.
	APIRouteWorkers map[string]int `json:"apiRouteWorkers,omitempty"`
	// APIIsolation runs every API request in a fresh VM, so no module state is
	// shared between requests. Slower; used automatically in dev so edits are
	// picked up. Default false.
	APIIsolation bool `json:"apiIsolation,omitempty"`
	// NodeWorkers forks this many Node worker processes for the API sidecar
	// (node/bun/deno runtimes) to use more than one CPU. Default 1: one
	// process, which serves requests itself.
	NodeWorkers int `json:"nodeWorkers,omitempty"`
	// SSRRuntime selects which runtime launches the SSR sidecar renderer.
	// "node" (default) = plain node on the staged driver, "bun" = `bun run`,
	// "deno" = `deno run --allow-net --allow-read --allow-env --allow-sys`.
	SSRRuntime string `json:"ssrRuntime,omitempty"`
	// RendererWorkers forks this many SSR renderer processes (node cluster) so
	// page/region rendering uses more than one CPU. Default 1 (single process).
	// Region/ISR caches are per-worker, and ISR disk persistence is disabled when
	// clustered.
	RendererWorkers int `json:"rendererWorkers,omitempty"`
	// Streaming forces ALL pages to render in streaming SSR mode,
	// regardless of per-page `export const config = { streaming: true }`.
	// When enabled, every page goes through the server renderer with
	// Suspense-based streaming (fallback -> resolved replacement).
	Streaming bool `json:"streaming,omitempty"`
}

type PathAlias struct {
	Prefix  string   `json:"prefix"`  // e.g. "@/*"
	Targets []string `json:"targets"` // e.g. ["./src/*"]
}

// PathAliases is a []PathAlias that also unmarshals the tsconfig-style object
// form used in krate.config.ts, e.g. `{ "@/*": ["./src/*"], "@/x": "./src/x" }`.
// The array form (`[{ prefix, targets }]`) remains supported.
type PathAliases []PathAlias

func (p *PathAliases) UnmarshalJSON(data []byte) error {
	trimmed := bytes.TrimSpace(data)
	if len(trimmed) == 0 || string(trimmed) == "null" {
		*p = nil
		return nil
	}
	switch trimmed[0] {
	case '[':
		var arr []PathAlias
		if err := json.Unmarshal(data, &arr); err != nil {
			return err
		}
		*p = arr
		return nil
	case '{':
		var obj map[string]json.RawMessage
		if err := json.Unmarshal(data, &obj); err != nil {
			return err
		}
		var out PathAliases
		for prefix, raw := range obj {
			var targets []string
			switch raw[0] {
			case '"':
				var s string
				if err := json.Unmarshal(raw, &s); err != nil {
					return err
				}
				targets = []string{s}
			case '[':
				if err := json.Unmarshal(raw, &targets); err != nil {
					return err
				}
			default:
				return fmt.Errorf("pathAliases value for %q must be a string or string[]", prefix)
			}
			if len(targets) > 0 {
				out = append(out, PathAlias{Prefix: prefix, Targets: targets})
			}
		}
		*p = out
		return nil
	}
	return fmt.Errorf("pathAliases must be an object or an array of { prefix, targets }")
}

type Redirect struct {
	Source      string `json:"source"`      // e.g. "/old-page"
	Destination string `json:"destination"` // e.g. "/new-page"
	Permanent   bool   `json:"permanent"`   // true = 301, false = 302
	// StatusCode is 301, 302, 303, 307 or 308 and wins over Permanent.
	StatusCode int `json:"statusCode,omitempty"`
	// Has and Missing add conditions on the request (query, header, cookie,
	// host). The rule applies only when every Has item matches and no
	// Missing item does.
	Has     []RouteCondition `json:"has,omitempty"`
	Missing []RouteCondition `json:"missing,omitempty"`
	// BasePath false matches Source and sends Destination as written, outside
	// the base path. Unset or true puts both under the base path.
	BasePath *bool `json:"basePath,omitempty"`
}

// Status returns the HTTP status the redirect answers with: StatusCode when
// set, else 301 for a permanent redirect and 302 otherwise.
func (r Redirect) Status() int {
	switch {
	case r.StatusCode != 0:
		return r.StatusCode
	case r.Permanent:
		return 301
	}
	return 302
}

// InBasePath reports whether the base path applies to this rule.
func (r Redirect) InBasePath() bool { return r.BasePath == nil || *r.BasePath }

// IsRedirectStatus reports whether code is a status a redirect rule may use.
func IsRedirectStatus(code int) bool {
	switch code {
	case 301, 302, 303, 307, 308:
		return true
	}
	return false
}

type Rewrite struct {
	Source      string           `json:"source"`      // e.g. "/legacy/*"
	Destination string           `json:"destination"` // e.g. "/docs/:splat"
	Has         []RouteCondition `json:"has,omitempty"`
	Missing     []RouteCondition `json:"missing,omitempty"`
}

// RouteCondition is one has or missing item of a redirect, rewrite or header
// rule. See the routesource package for the matching rules.
type RouteCondition = routesource.Condition

type SEOConfig struct {
	BaseURL       string `json:"baseUrl,omitempty"`     // e.g. "https://example.com"
	SiteName      string `json:"siteName,omitempty"`    // e.g. "My Site"
	Description   string `json:"description,omitempty"` // default meta description
	Image         string `json:"image,omitempty"`       // default OG image URL
	TitleTemplate string `json:"titleTemplate,omitempty"`
	Twitter       string `json:"twitter,omitempty"`    // default twitter:site handle
	ThemeColor    string `json:"themeColor,omitempty"` // browser theme-color
	Locale        string `json:"locale,omitempty"`     // default <html lang> / og:locale
	Icon          string `json:"icon,omitempty"`       // favicon URL, emitted as <link rel="icon">
}

// SiteConfig is the canonical site metadata block. It overlaps `seo` (which is
// retained as an alias) and adds title template, twitter handle, theme color,
// and locale. Values here win over the equivalent `seo` fields.
type SiteConfig struct {
	URL           string `json:"url,omitempty"`
	Name          string `json:"name,omitempty"`
	Description   string `json:"description,omitempty"`
	Image         string `json:"image,omitempty"`
	TitleTemplate string `json:"titleTemplate,omitempty"`
	Twitter       string `json:"twitter,omitempty"`
	ThemeColor    string `json:"themeColor,omitempty"`
	Locale        string `json:"locale,omitempty"`
	// Icon is the favicon, written as <link rel="icon"> on every page that
	// does not set its own icon. Without it no favicon link is emitted (a
	// public/favicon.ico is found by browsers without one).
	Icon string `json:"icon,omitempty"`
	// HTMLAttributes and BodyAttributes are set on every page's <html> and
	// <body> element. A page or layout refines them with <html> and <body>
	// elements inside <Head>.
	HTMLAttributes AttrMap `json:"htmlAttributes,omitempty"`
	BodyAttributes AttrMap `json:"bodyAttributes,omitempty"`
}

func (s SiteConfig) isZero() bool {
	return s.URL == "" && s.Name == "" && s.Description == "" && s.Image == "" && s.TitleTemplate == "" &&
		s.Twitter == "" && s.ThemeColor == "" && s.Locale == "" && s.Icon == "" && len(s.HTMLAttributes) == 0 && len(s.BodyAttributes) == 0
}

// AttrMap is a set of HTML attributes. In the config a value is a string or a
// number; true writes a bare attribute, false and null drop it.
type AttrMap map[string]string

// UnmarshalJSON reads an attribute object with string, number and boolean values.
func (m *AttrMap) UnmarshalJSON(data []byte) error {
	var raw map[string]interface{}
	if err := json.Unmarshal(data, &raw); err != nil {
		return fmt.Errorf("expected an object of attributes: %w", err)
	}
	out, err := AttrMapFrom(raw)
	if err != nil {
		return err
	}
	*m = out
	return nil
}

// AttrMapFrom converts a decoded config object into an AttrMap.
func AttrMapFrom(raw map[string]interface{}) (AttrMap, error) {
	out := AttrMap{}
	for k, v := range raw {
		if !validAttrName(k) {
			return nil, fmt.Errorf("site attributes: %q is not a valid HTML attribute name (use names like class, lang or data-theme)", k)
		}
		switch t := v.(type) {
		case string:
			out[k] = t
		case float64:
			out[k] = strconv.FormatFloat(t, 'f', -1, 64)
		case bool:
			if t {
				out[k] = ""
			}
		case nil:
		default:
			return nil, fmt.Errorf("attribute %q must be a string, number or boolean", k)
		}
	}
	return out, nil
}

func validAttrName(k string) bool {
	if k == "" {
		return false
	}
	for i := 0; i < len(k); i++ {
		c := k[i]
		alpha := c >= 'a' && c <= 'z' || c >= 'A' && c <= 'Z' || c == '_' || c == ':'
		if i == 0 && !alpha || !alpha && !(c >= '0' && c <= '9') && c != '-' && c != '.' {
			return false
		}
	}
	return true
}

// EffectiveSEO folds the `site` block over `seo` (site wins per field).
func (c *Config) EffectiveSEO() SEOConfig {
	s := c.SEO
	site := c.Site
	if site.URL != "" {
		s.BaseURL = site.URL
	}
	if site.Name != "" {
		s.SiteName = site.Name
	}
	if site.Description != "" {
		s.Description = site.Description
	}
	if site.Image != "" {
		s.Image = site.Image
	}
	if site.TitleTemplate != "" {
		s.TitleTemplate = site.TitleTemplate
	}
	if site.Twitter != "" {
		s.Twitter = site.Twitter
	}
	if site.ThemeColor != "" {
		s.ThemeColor = site.ThemeColor
	}
	if site.Locale != "" {
		s.Locale = site.Locale
	}
	if site.Icon != "" {
		s.Icon = site.Icon
	}
	return s
}

type RobotsConfig struct {
	Allow    string `json:"allow,omitempty"`    // e.g. "/" (default: all)
	Disallow string `json:"disallow,omitempty"` // e.g. "/admin/"
	Sitemap  string `json:"sitemap,omitempty"`  // e.g. "https://example.com/sitemap.xml"
}

// I18nConfig configures multi-language docs. Locales live in subdirectories of
// the docs content dir (e.g. src/content/docs/fr/...); the default locale is
// unprefixed (/docs/...) and other locales are path-prefixed (/fr/docs/...).
type I18nConfig struct {
	// DefaultLocale is the unprefixed locale (e.g. "en").
	DefaultLocale string `json:"defaultLocale,omitempty"`
	// Locales lists every locale, including the default (e.g. ["en","fr","ja"]).
	Locales []string `json:"locales,omitempty"`
	// LocaleLabels maps a locale code to a display label (e.g. {"fr":"Français"}).
	LocaleLabels map[string]string `json:"localeLabels,omitempty"`
	// Routing is the URL strategy; only "prefix" is supported.
	Routing string `json:"routing,omitempty"`
}

// Enabled reports whether multi-language docs are configured.
func (c I18nConfig) Enabled() bool { return len(c.Locales) > 0 }

// VersionsConfig configures versioned docs. Each version lives in a
// subdirectory of the docs content dir (src/content/docs/<version>/...); the
// current version is mounted unprefixed.
type VersionsConfig struct {
	// Current is the unprefixed version (e.g. "v2").
	Current string `json:"current,omitempty"`
	// Versions lists every version, newest first (e.g. ["v2","v1"]).
	Versions []string `json:"versions,omitempty"`
	// Labels maps a version to a display label (e.g. {"v2":"Latest"}).
	Labels map[string]string `json:"labels,omitempty"`
	// Banner shows an "old version" banner when viewing a non-current version.
	// A nil pointer defaults to true.
	Banner *bool `json:"banner,omitempty"`
}

// Enabled reports whether versioned docs are configured.
func (c VersionsConfig) Enabled() bool { return len(c.Versions) > 0 }

// BannerEnabled reports whether the old-version banner is on (default true).
func (c VersionsConfig) BannerEnabled() bool { return c.Banner == nil || *c.Banner }

// DceCfg configures dead-code elimination for emitted CSS and JS. Both default
// on (conservative). Aggressive additionally drops local helper functions the
// reference scan cannot prove are unused, which is riskier.
type DceCfg struct {
	CSS        *bool `json:"css,omitempty"`
	JS         *bool `json:"js,omitempty"`
	Aggressive *bool `json:"aggressive,omitempty"`
}

func (d DceCfg) CSSEnabled() bool        { return d.CSS == nil || *d.CSS }
func (d DceCfg) JSEnabled() bool         { return d.JS == nil || *d.JS }
func (d DceCfg) AggressiveEnabled() bool { return d.Aggressive != nil && *d.Aggressive }

// GoAPIDep is a third-party module required by Go API routes.
type GoAPIDep struct {
	Path    string `json:"path"`
	Version string `json:"version"`
}

// GoAPIReplace is a `replace` directive for the generated Go API module.
type GoAPIReplace struct {
	From string `json:"from"`
	To   string `json:"to"`
}

// GoAPICfg configures the Go API sidecar build (src/api/*.go).
type GoAPICfg struct {
	Enabled  *bool          `json:"enabled,omitempty"`
	Module   string         `json:"module,omitempty"`
	Deps     []GoAPIDep     `json:"deps,omitempty"`
	Replaces []GoAPIReplace `json:"replaces,omitempty"`
	Tidy     *bool          `json:"tidy,omitempty"`
}

func (g GoAPICfg) EnabledOrDefault() bool { return g.Enabled == nil || *g.Enabled }

// GoDep is a third-party module required by the generated Go module.
type GoDep struct {
	Path    string `json:"path"`
	Version string `json:"version"`
}

// GoExclude is an `exclude` directive for the generated Go module.
type GoExclude struct {
	Path    string `json:"path"`
	Version string `json:"version"`
}

// GoReplace is a `replace` directive for the generated Go module.
type GoReplace struct {
	From string `json:"from"`
	To   string `json:"to"`
}

// GoCfg configures the unified Go module that hosts API routes (src/api/*.go)
// and Go components (src/components/*.go). It folds in and supersedes the older
// goApi config (see EffectiveGo).
type GoCfg struct {
	Enabled       *bool       `json:"enabled,omitempty"`
	Module        string      `json:"module,omitempty"`
	Deps          []GoDep     `json:"deps,omitempty"`
	Replaces      []GoReplace `json:"replaces,omitempty"`
	Exclude       []GoExclude `json:"exclude,omitempty"`
	Tidy          *bool       `json:"tidy,omitempty"`
	ComponentDirs []string    `json:"componentDirs,omitempty"`
	APIDirs       []string    `json:"apiDirs,omitempty"`
	APIEnabled    *bool       `json:"apiEnabled,omitempty"`
}

func (g GoCfg) EnabledOrDefault() bool { return g.Enabled == nil || *g.Enabled }
func (g GoCfg) APIEnabledOrDefault() bool {
	if g.APIEnabled != nil {
		return *g.APIEnabled
	}
	return true
}
func (g GoCfg) TidyOrDefault() bool { return g.Tidy != nil && *g.Tidy }

// ComponentDirList returns the component search dirs (default src/components).
func (g GoCfg) ComponentDirList() []string {
	if len(g.ComponentDirs) > 0 {
		return g.ComponentDirs
	}
	return []string{"src/components"}
}

// APIDirList returns the API route search dirs (default src/api).
func (g GoCfg) APIDirList() []string {
	if len(g.APIDirs) > 0 {
		return g.APIDirs
	}
	return []string{"src/api"}
}

// EffectiveGo returns the unified Go config, folding in legacy goApi values for
// any field the `go` block leaves unset.
func (c *Config) EffectiveGo() GoCfg {
	g := c.Go
	legacy := c.GoAPI
	if g.Enabled == nil {
		g.Enabled = legacy.Enabled
	}
	if g.Module == "" {
		g.Module = legacy.Module
	}
	if len(g.Deps) == 0 && len(legacy.Deps) > 0 {
		for _, d := range legacy.Deps {
			g.Deps = append(g.Deps, GoDep(d))
		}
	}
	if len(g.Replaces) == 0 && len(legacy.Replaces) > 0 {
		for _, r := range legacy.Replaces {
			g.Replaces = append(g.Replaces, GoReplace(r))
		}
	}
	if g.Tidy == nil {
		g.Tidy = legacy.Tidy
	}
	return g
}

// FontsCfg configures web-font handling. Preload emits `<link rel="preload">`
// for fonts declared in the global stylesheet; Display sets the default
// `font-display` applied to `@font-face` blocks that omit it.
type FontsCfg struct {
	Preload *bool  `json:"preload,omitempty"`
	Display string `json:"display,omitempty"`
	// PreloadLimit caps how many fonts are preloaded per page (default 4). A
	// `/* no-preload */` comment inside an @font-face block opts that face out.
	PreloadLimit int `json:"preloadLimit,omitempty"`
}

func (f FontsCfg) PreloadEnabled() bool { return f.Preload == nil || *f.Preload }

// DisplayValue returns the `font-display` keyword to inject, or "" to leave
// `@font-face` blocks untouched. Defaults to "swap"; "off"/"none" disables it.
func (f FontsCfg) DisplayValue() string {
	v := f.Display
	if v == "" {
		v = "swap"
	}
	if v == "off" || v == "none" {
		return ""
	}
	return v
}

// CompatConfig selects the browser-compatibility output mode. In "legacy" and
// "hybrid" modes, CSS Signals compile to class-based CSS plus a tiny scoped
// shim instead of :has(), so the same page works on browsers without :has().
type CompatConfig struct {
	// Mode is "modern" (default), "legacy", or "hybrid". "hybrid" emits both
	// the :has() rules and the legacy rules, selected at runtime by a feature
	// query, so modern browsers keep zero-JS CSS signals.
	Mode string `json:"mode,omitempty"`
	// UserAgent (hybrid only) additionally emits a legacy-optimized document
	// that `krate serve`/SSR may select from the User-Agent header, so strictly
	// legacy visitors download less. Opt-in; ignored by static hosts.
	UserAgent bool `json:"userAgent,omitempty"`
}

// ModeOrDefault returns the normalized compat mode (default "modern").
func (c CompatConfig) ModeOrDefault() string {
	m := strings.ToLower(strings.TrimSpace(c.Mode))
	if m == "" {
		return "modern"
	}
	return m
}

// CompressConfig controls build-time precompression: `krate build` writes `.br`
// and/or `.gz` siblings beside compressible assets, which `krate serve` (and
// static hosts like Cloudflare Pages/Netlify) can send when the client supports
// them. On by default for production builds; set a field to false to turn that
// encoding off. `krate build --precompress` forces both on.
type CompressConfig struct {
	// Brotli and Gzip are nil when unset, which means on.
	Brotli *bool `json:"brotli,omitempty"`
	Gzip   *bool `json:"gzip,omitempty"`
}

// BrotliOn reports whether .br siblings are written (default true).
func (c CompressConfig) BrotliOn() bool { return c.Brotli == nil || *c.Brotli }

// GzipOn reports whether .gz siblings are written (default true).
func (c CompressConfig) GzipOn() bool { return c.Gzip == nil || *c.Gzip }

// CompressOff returns a config with both encodings disabled.
func CompressOff() CompressConfig {
	off := false
	return CompressConfig{Brotli: &off, Gzip: &off}
}

type Config struct {
	Entry     string `json:"entry"`
	OutDir    string `json:"outDir"`
	PagesDir  string `json:"pagesDir"`
	PublicDir string `json:"publicDir"`
	// Extends merges one or more base configs (relative paths or packages)
	// underneath this one. Additive array keys (plugins, redirects, ...) are
	// concatenated; objects are deep-merged with this config winning.
	Extends     StringList      `json:"extends,omitempty"`
	Minify      bool            `json:"minify"`
	MinifyHTML  bool            `json:"minifyHTML,omitempty"`
	MinifyCSS   bool            `json:"minifyCSS,omitempty"`
	MinifyJS    bool            `json:"minifyJS,omitempty"`
	Sourcemap   bool            `json:"sourcemap"`
	DevServer   DevServer       `json:"devServer"`
	Logs        LogsConfig      `json:"logs,omitempty"`
	UpdateCheck *bool           `json:"updateNotifier,omitempty"` // once-a-day update line (default true)
	Server      ServerConfig    `json:"server,omitempty"`
	CORS        CORSConfig      `json:"cors,omitempty"`
	API         APIConfig       `json:"api,omitempty"`
	Plugins     []PluginConfig  `json:"plugins,omitempty"`
	Markdown    markdown.Config `json:"markdown,omitempty"`
	Highlight   HighlightConfig `json:"highlight,omitempty"`
	Tailwind    TailwindCfg     `json:"tailwind,omitempty"`
	CSP         CSPConfig       `json:"csp,omitempty"`
	Runtime     string          `json:"runtime,omitempty"`
	// ClientRuntime tunes the browser runtime chunk.
	ClientRuntime ClientRuntimeConfig `json:"clientRuntime,omitempty"`
	SSR           SSRConfig           `json:"ssr,omitempty"`
	Cache         CacheConfig         `json:"cache,omitempty"`
	PathAliases   PathAliases         `json:"pathAliases,omitempty"` // from tsconfig.json paths or config object
	TSBaseDir     string              `json:"tsBaseDir,omitempty"`   // baseUrl resolved to absolute path
	TSBaseURL     string              `json:"-"`                     // tsconfig baseUrl, absolute; empty when tsconfig sets none
	Redirects     []Redirect          `json:"redirects,omitempty"`   // config-based redirects
	Rewrites      []Rewrite           `json:"rewrites,omitempty"`    // config-based rewrites
	SEO           SEOConfig           `json:"seo,omitempty"`         // SEO metadata (baseUrl, siteName, description)
	Site          SiteConfig          `json:"site,omitempty"`        // canonical site metadata (supersedes seo)
	Robots        RobotsConfig        `json:"robots,omitempty"`      // robots.txt config
	I18n          I18nConfig          `json:"i18n,omitempty"`        // multi-language docs
	Versions      VersionsConfig      `json:"versions,omitempty"`    // versioned docs
	Dce           DceCfg              `json:"dce,omitempty"`         // CSS/JS dead-code elimination
	Fonts         FontsCfg            `json:"fonts,omitempty"`       // web-font preload + font-display
	GoAPI         GoAPICfg            `json:"goApi,omitempty"`       // Go API sidecar module/deps (legacy; see Go)
	Go            GoCfg               `json:"go,omitempty"`          // unified Go module: API routes + components
	Compat        CompatConfig        `json:"compat,omitempty"`      // browser compatibility output mode
	Compress      CompressConfig      `json:"compress,omitempty"`    // build-time precompression (.br/.gz)
	Head          HeadConfig          `json:"head,omitempty"`        // site-wide <head> injection
	Security      SecurityConfig      `json:"security,omitempty"`    // security header overrides
	Headers       []HeaderRule        `json:"headers,omitempty"`     // custom response headers
	Images        ImagesConfig        `json:"images,omitempty"`      // responsive-image pipeline
	Deploy        DeployConfig        `json:"deploy,omitempty"`      // deploy adapter + options
	Auth          AuthConfig          `json:"auth,omitempty"`        // authentication: providers, sessions, 2FA, passkeys
	React         ReactConfig         `json:"react,omitempty"`       // real-React islands

	// ServerExternalPackages lists npm packages that server bundles (API
	// routes, the node deploy bundle) leave out of the bundle and load from
	// node_modules at run time, like Next's serverExternalPackages. Packages
	// that contain a native .node addon are detected and treated this way
	// without being listed. A route that imports one runs on the Node sidecar.
	ServerExternalPackages []string `json:"serverExternalPackages,omitempty"`

	// OutputFileTracingIncludes maps a route key (or "*" for all) to globs of
	// project files copied into the node deploy output next to server.mjs, for
	// files that import tracing cannot see (a worker entry loaded by path, a
	// platform binary chosen by a computed require). Globs are relative to the
	// project root and must stay inside it, unless outputFileTracingRoot is
	// set: then they may climb out of the project but not out of that root.
	OutputFileTracingIncludes map[string][]string `json:"outputFileTracingIncludes,omitempty"`

	// OutputFileTracingRoot is the directory the node deploy output mirrors,
	// like Next's outputFileTracingRoot: the monorepo root. When set, server.mjs
	// is written to .krate/server/<project relative to the root>/server.mjs,
	// outputFileTracingIncludes globs may point outside the project (as long as
	// their real path stays inside the root) and land at their root-relative
	// path, and the traced node_modules sits at .krate/server/node_modules.
	// Relative paths resolve against the project root; the root must contain
	// the project.
	OutputFileTracingRoot string `json:"outputFileTracingRoot,omitempty"`

	// EnvDir is the directory the .env files are read from (default: the
	// project root). Relative paths resolve against the project root and may
	// point at a parent directory, such as a monorepo root.
	EnvDir string `json:"envDir,omitempty"`

	// EnvPrefix lists the name prefixes of the environment variables that are
	// inlined into client code and static output (default ["KRATE_PUBLIC_"]).
	// Each prefix must end in "_"; an empty prefix would expose every variable.
	// A migrated Next.js app lists "NEXT_PUBLIC_" as well to keep its names.
	EnvPrefix StringList `json:"envPrefix,omitempty"`

	// SharedChunks writes the hydration code of imported client components to
	// shared chunks instead of every page script. Nil means enabled.
	SharedChunks *bool `json:"sharedChunks,omitempty"`

	// BasePath is the URL path prefix the whole site is served under (e.g.
	// "/docs"). Empty takes the path of site.url; "/" forces the root. Read it
	// through BaseURLPath, which applies both rules.
	BasePath string `json:"basePath,omitempty"`

	// SPA enables the client-side router (link interception, prefetch, and
	// history navigation). Nil means enabled; false keeps normal full-page
	// navigation and omits the router from the shared runtime.
	SPA *bool `json:"spa,omitempty"`

	// TrailingSlash is the page URL form every server honours (krate serve and
	// start, the node, vercel, netlify and cloudflare targets): "always" ("" is
	// the same) redirects /x to /x/, "never" redirects /x/ to /x, "ignore"
	// serves both without redirecting. Read it through TrailingSlashMode.
	TrailingSlash string `json:"trailingSlash,omitempty"`

	// Prefetch is the default link prefetch mode: "" or "intent" prefetches
	// on hover, focus and touch; "viewport" also prefetches links that scroll
	// into view (capped per page). A Link's own prefetch prop wins.
	Prefetch string `json:"prefetch,omitempty"`

	// ViewTransitions controls the View Transitions API integration. "" or
	// "auto" (default) enables it (same-document SPA morphs + a cross-document
	// @view-transition rule); "off" disables it.
	ViewTransitions string `json:"-"`

	// PPR enables Partial Prerendering region caching for non-ISR pages: every
	// dynamic region is cached with PPRRevalidate seconds and revalidated in
	// the background (stale-while-revalidate). Per-region `export const
	// revalidate` directives override the window.
	PPR           bool `json:"-"`
	PPRRevalidate int  `json:"-"`

	// Output selects the site output mode. "" (default) allows request-time
	// rendering (SSR/ISR/streaming + dynamic route fallbacks). "static" makes
	// the build fully static: dynamic routes render only the params returned by
	// generateStaticParams, unknown params 404, and SSR/ISR/streaming are
	// disabled. Per-page `export const dynamicParams = true` can re-enable
	// dynamic fallback for a specific route.
	Output string `json:"output,omitempty"`

	// Server components: build-time rendered, no client JS shipped
	// Can also be marked via // @server directive or *.server.tsx file convention
	ServerComponents []string `json:"serverComponents,omitempty"`

	// Runtime server components: executed at runtime via quickjs or sidecar
	// Can also be marked via // @runtime directive or *.runtime.tsx file convention
	RuntimeComponents []string `json:"runtimeComponents,omitempty"`

	// Server directories: all components in these dirs are treated as @server.
	// Paths are relative to project root (e.g. "src/components/server").
	ServerDirs []string `json:"serverDirs,omitempty"`

	// CSSImportRoots are extra directories (relative to the project root, or
	// absolute) that stylesheets may @import and url() from, beyond the
	// project root, node_modules and the enclosing monorepo workspace root.
	CSSImportRoots []string `json:"cssImportRoots,omitempty"`

	// Runtime directories: all components in these dirs are treated as @runtime.
	// Paths are relative to project root (e.g. "src/components/runtime").
	RuntimeDirs []string `json:"runtimeDirs,omitempty"`

	// HostFunctions marks host code for the native target: function names or
	// file paths. Host code runs in the native process, not the webview.
	HostFunctions []string `json:"hostFunctions,omitempty"`

	// HostDirs: every module in these dirs is host code (native target).
	// Paths are relative to project root.
	HostDirs []string `json:"hostDirs,omitempty"`

	// Native configures the desktop target (`krate native`).
	Native *NativeConfig `json:"native,omitempty"`

	// Content declares typed content collections (`content: defineContent({...})`
	// or a plain object). Each key is a collection name mapping to a `dir` and
	// a frontmatter `schema`. Krate validates entries and generates types.
	Content map[string]any `json:"content,omitempty"`

	// Checks configures compiler-enforced quality gates (a11y/SEO/perf). When
	// present and active, `krate build` runs the rules and fails on findings at
	// or above the configured `failOn` severity. `krate check` uses the same
	// rules. See internal/check.
	Checks map[string]any `json:"checks,omitempty"`

	// TSCompilerOptions holds the tsconfig.json compilerOptions that change
	// how TypeScript is lowered when Krate strips types (see internal/tsstrip).
	// Read from tsconfig.json, not krate.config, so it is not a config key.
	TSCompilerOptions TSCompilerOptions `json:"-"`
}

func (c *Config) ShouldMinifyHTML() bool { return c.MinifyHTML || c.Minify }
func (c *Config) ShouldMinifyCSS() bool  { return c.MinifyCSS || c.Minify }
func (c *Config) ShouldMinifyJS() bool   { return c.MinifyJS || c.Minify }

// SharedChunksOn reports whether imported client components hydrate from
// shared chunks (sharedChunks, on unless set to false).
func (c *Config) SharedChunksOn() bool { return c.SharedChunks == nil || *c.SharedChunks }

// ShouldPrecompress reports whether build-time precompression is enabled. It is
// on unless both encodings are turned off.
func (c *Config) ShouldPrecompress() bool { return c.Compress.BrotliOn() || c.Compress.GzipOn() }

// ServerPort returns the listen port for `krate serve`: server.port, else
// devServer.port, else 3000.
func (c *Config) ServerPort() int {
	if c.Server.Port != 0 {
		return c.Server.Port
	}
	if c.DevServer.Port != 0 {
		return c.DevServer.Port
	}
	return 3000
}

// DevPort returns the listen port for `krate dev`: devServer.port wins, then
// server.port, then 3000.
func (c *Config) DevPort() int {
	if c.DevServer.Port != 0 {
		return c.DevServer.Port
	}
	if c.Server.Port != 0 {
		return c.Server.Port
	}
	return 3000
}

// MaxBodyBytes returns the request body cap for general (page/middleware)
// requests, honoring server.maxBodySize when set.
func (c *Config) MaxBodyBytes() int64 {
	if c.Server.MaxBodySize > 0 {
		return c.Server.MaxBodySize
	}
	return defaultMaxBodyBytes
}

// MaxAPIBodyBytes returns the request body cap for API requests (larger default).
func (c *Config) MaxAPIBodyBytes() int64 {
	if c.Server.MaxBodySize > 0 {
		return c.Server.MaxBodySize
	}
	return defaultMaxAPIBodyBytes
}

// ClientRuntimeConfig configures the shared browser runtime chunk.
type ClientRuntimeConfig struct {
	// Exports is "auto" (default): production builds define on window only
	// the runtime exports the site's code references. "all" defines every
	// export, for code the build cannot see.
	Exports string `json:"exports,omitempty"`
}

// AllRuntimeExports reports whether clientRuntime.exports is "all".
func (c *Config) AllRuntimeExports() bool {
	return c.ClientRuntime.Exports == "all"
}

// SPAEnabled reports whether the client-side router is enabled (default true).
func (c *Config) SPAEnabled() bool {
	return c.SPA == nil || *c.SPA
}

// TrailingSlashMode returns trailingSlash as "always", "never" or "ignore";
// an unset or unknown value is "always" (Validate rejects unknown ones).
func (c *Config) TrailingSlashMode() string {
	switch c.TrailingSlash {
	case "never", "ignore":
		return c.TrailingSlash
	}
	return "always"
}

// BaseURLPath returns the path the site is served under, normalized to either
// "" or "/prefix" (no trailing slash). An explicit basePath wins; otherwise it
// is the path of site.url, so one setting says where the site lives.
func (c *Config) BaseURLPath() string {
	p := strings.TrimSpace(c.BasePath)
	if p == "" {
		p = c.siteURLPath()
	}
	if p == "" || p == "/" {
		return ""
	}
	if !strings.HasPrefix(p, "/") {
		p = "/" + p
	}
	return strings.TrimRight(p, "/")
}

// siteURLPath returns the escaped path of the configured site URL, or "" when
// there is none or it does not parse.
func (c *Config) siteURLPath() string {
	raw := strings.TrimSpace(c.Site.URL)
	if raw == "" {
		raw = strings.TrimSpace(c.SEO.BaseURL)
	}
	if raw == "" {
		return ""
	}
	u, err := url.Parse(raw)
	if err != nil || u.Host == "" {
		return ""
	}
	return u.EscapedPath()
}

func Default() *Config {
	return &Config{
		Entry:     "src/index.tsx",
		OutDir:    "dist",
		PagesDir:  "src/pages",
		PublicDir: "public",
		Minify:    true,
		Sourcemap: false,
		Markdown:  markdown.DefaultConfig(),
		Tailwind:  TailwindCfg{Preflight: true},
	}
}

// Warnings collects non-fatal config issues (unknown keys, suspicious values).
// It is populated by Load and read by the CLI to print notices. Loads run one
// at a time (warningsMu), so concurrent callers use LoadWithWarnings to get
// the warnings of their own load.
var Warnings []string

// warningsMu serializes the loads that reset and fill Warnings.
var warningsMu sync.Mutex

// Validate runs semantic checks on a loaded config. Fatal issues are returned
// as an error; tolerated-but-suspicious ones are appended to Warnings.
func (c *Config) ValidateConfig() error {
	warnings, err := c.Validate()
	if err != nil {
		return err
	}
	Warnings = append(Warnings, warnings...)
	return nil
}

// LoadOptions carries the build context: the config path plus the command and
// resolved mode, which are passed to a function-form `defineConfig` and used to
// pick environment files.
type LoadOptions struct {
	ConfigPath string
	Command    string // "build" | "dev" | "serve" | ...
	Mode       string // resolved environment mode (production/development/custom)
}

// Load reads the krate config. If configPath is provided and non-empty, it uses
// that file directly. Otherwise it looks for krate.config.ts in root.
func Load(root string, configPath ...string) (*Config, error) {
	opts := LoadOptions{}
	if len(configPath) > 0 {
		opts.ConfigPath = configPath[0]
	}
	return LoadWith(root, opts)
}

// resolveConfigPath resolves an explicit config path against the project root.
func resolveConfigPath(root, path string) string {
	if filepath.IsAbs(path) {
		return path
	}
	return filepath.Join(root, path)
}

// CheckExplicitConfig fails when a config file named on the command line
// (--config) is missing or not a regular file. Without it a mistyped path would
// silently fall back to the defaults. Auto-discovery with no config file is
// still valid and never reaches this check.
func CheckExplicitConfig(root, path string) error {
	if path == "" {
		return nil
	}
	resolved := resolveConfigPath(root, path)
	info, err := os.Stat(resolved)
	switch {
	case err == nil && info.IsDir():
		return fmt.Errorf("--config %s is a directory, expected a config file such as krate.config.ts", path)
	case err == nil:
		return nil
	case os.IsNotExist(err):
		msg := fmt.Sprintf("--config %s: file not found", path)
		if !filepath.IsAbs(path) {
			msg += fmt.Sprintf(" (looked in %s; relative paths are resolved against the project directory)", resolved)
		}
		return errors.New(msg)
	default:
		return fmt.Errorf("--config %s: cannot read the config file: %w", path, err)
	}
}

// LoadWith loads the config with an explicit command/mode context.
func LoadWith(root string, opts LoadOptions) (*Config, error) {
	cfg, _, err := LoadWithWarnings(root, opts)
	return cfg, err
}

// LoadWithWarnings is LoadWith that also returns the warnings of this load
// (what Warnings holds once it returns).
func LoadWithWarnings(root string, opts LoadOptions) (*Config, []string, error) {
	warningsMu.Lock()
	defer warningsMu.Unlock()
	cfg, err := loadWith(root, opts)
	return cfg, append([]string(nil), Warnings...), err
}

func loadWith(root string, opts LoadOptions) (*Config, error) {
	Warnings = nil
	cfg := Default()

	tsPath := ""
	if opts.ConfigPath != "" {
		if err := CheckExplicitConfig(root, opts.ConfigPath); err != nil {
			return nil, err
		}
		tsPath = resolveConfigPath(root, opts.ConfigPath)
	} else {
		for _, name := range []string{"krate.config.ts", "krate.config.js", "krate.config.mjs", "krate.config.json"} {
			p := filepath.Join(root, name)
			if _, err := os.Stat(p); err == nil {
				tsPath = p
				break
			}
		}
		if tsPath == "" {
			tsPath = filepath.Join(root, "krate.config.ts")
		}
	}

	if _, err := os.Stat(tsPath); err == nil {
		merged, loadErr := loadConfigMerged(tsPath, opts, map[string]bool{})
		switch {
		case loadErr == nil:
			if uerr := json.Unmarshal(merged, cfg); uerr != nil {
				return nil, describeUnmarshalError(filepath.Base(tsPath), uerr)
			}
			if err := applyNormalizedKeys(merged, cfg); err != nil {
				return nil, fmt.Errorf("config %s: %w", filepath.Base(tsPath), err)
			}
			Warnings = append(Warnings, UnknownKeyWarnings(merged)...)
		case errors.Is(loadErr, errStaticFallback):
			// Simple literal configs the embedded runtime cannot run are parsed
			// statically (extends is not supported on this path).
			src, _ := os.ReadFile(tsPath)
			var cause error
			var fb *staticFallbackError
			if errors.As(loadErr, &fb) {
				cause = fb.cause
			}
			if parseErr := parseTSConfig(string(src), cfg); parseErr != nil {
				var te *staticTypeError
				if errors.As(parseErr, &te) {
					return nil, describeUnmarshalError(filepath.Base(tsPath), te.err)
				}
				if cause != nil {
					return nil, fmt.Errorf("parsing config %s: %w (the embedded evaluator could not run it either: %v; "+
						"the static parser only reads a plain `export default { ... }` literal)", tsPath, parseErr, cause)
				}
				return nil, fmt.Errorf("parsing config %s: %w", tsPath, parseErr)
			}
			if cause != nil {
				Warnings = append(Warnings, "config was parsed statically because the embedded evaluator could not run it: "+cause.Error())
			}
			if bytes.Contains(src, []byte("extends")) {
				Warnings = append(Warnings, "extends is ignored when the config is parsed statically")
			}
		default:
			return nil, loadErr
		}
		// Resolve plugin module paths relative to the config directory.
		dir := filepath.Dir(tsPath)
		for i, p := range cfg.Plugins {
			if p.Module != "" && !filepath.IsAbs(p.Module) {
				cfg.Plugins[i].Module = filepath.Join(dir, p.Module)
			}
		}
	}

	if err := cfg.ValidateConfig(); err != nil {
		return nil, fmt.Errorf("invalid config: %w", err)
	}

	cfg.Resolve(root)

	cfg.LoadTSConfigPaths(root)

	return cfg, nil
}

// ParseOptions unmarshals the plugin's Options map into a typed struct via JSON round-trip.
func (pc PluginConfig) ParseOptions(dest interface{}) error {
	data, err := json.Marshal(pc.Options)
	if err != nil {
		return fmt.Errorf("marshaling plugin options: %w", err)
	}
	if err := json.Unmarshal(data, dest); err != nil {
		return fmt.Errorf("unmarshaling plugin options into %T: %w", dest, err)
	}
	return nil
}

func (c *Config) Resolve(root string) {
	if !filepath.IsAbs(c.Entry) {
		c.Entry = filepath.Join(root, c.Entry)
	}
	if !filepath.IsAbs(c.OutDir) {
		c.OutDir = filepath.Join(root, c.OutDir)
	}
	if !filepath.IsAbs(c.PagesDir) {
		c.PagesDir = filepath.Join(root, c.PagesDir)
	}
	if !filepath.IsAbs(c.PublicDir) {
		c.PublicDir = filepath.Join(root, c.PublicDir)
	}
	if c.EnvDir != "" && !filepath.IsAbs(c.EnvDir) {
		c.EnvDir = filepath.Join(root, c.EnvDir)
	}
	if c.OutputFileTracingRoot != "" && !filepath.IsAbs(c.OutputFileTracingRoot) {
		c.OutputFileTracingRoot = filepath.Join(root, c.OutputFileTracingRoot)
	}
	// Fold the legacy goApi block into the unified go config once, so the rest
	// of the codebase reads a single normalized field (c.Go).
	c.Go = c.EffectiveGo()
	// Fold the `site` block over `seo` so downstream code reads c.SEO.
	c.SEO = c.EffectiveSEO()
	// Config-level markdown transforms become community plugins that run on
	// AfterMarkdownParse (see defineMarkdownPlugin).
	if len(c.Markdown.Plugins) > 0 {
		existing := make(map[string]bool, len(c.Plugins))
		for _, p := range c.Plugins {
			if p.Module != "" {
				existing[p.Module] = true
			}
		}
		for i, mod := range c.Markdown.Plugins {
			if mod == "" {
				continue
			}
			abs := mod
			if !filepath.IsAbs(abs) {
				abs = filepath.Join(root, abs)
			}
			if existing[abs] {
				continue
			}
			c.Plugins = append(c.Plugins, PluginConfig{
				Name:   fmt.Sprintf("markdown-transform-%d", i+1),
				Module: abs,
				Order:  60,
			})
			existing[abs] = true
		}
	}
}

// TSCompilerOptions are the tsconfig.json compilerOptions Krate honours when
// stripping TypeScript from pages and components.
type TSCompilerOptions struct {
	ExperimentalDecorators  bool
	UseDefineForClassFields *bool
}

// DefaultEnvPrefix is the prefix of the environment variables Krate inlines
// into client code unless envPrefix says otherwise.
const DefaultEnvPrefix = "KRATE_PUBLIC_"

// PublicEnvPrefixes returns the configured envPrefix list, or the default.
func (c *Config) PublicEnvPrefixes() []string {
	if c == nil || len(c.EnvPrefix) == 0 {
		return []string{DefaultEnvPrefix}
	}
	return []string(c.EnvPrefix)
}

// CacheBytes is ssr.cacheMemory in bytes, 0 when unset (the runtime default).
func (s SSRConfig) CacheBytes() int64 {
	if s.CacheMemory <= 0 {
		return 0
	}
	return int64(s.CacheMemory) << 20
}
