package bundler

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"hash/fnv"
	"os"
	"path/filepath"
	"slices"
	"strconv"
	"strings"
	"sync"
	"time"

	"github.com/kratejs/krate/packages/compiler/ast"
	"github.com/kratejs/krate/packages/compiler/internal/css"
	"github.com/kratejs/krate/packages/compiler/internal/diag"
	"github.com/kratejs/krate/packages/compiler/internal/escape"
	"github.com/kratejs/krate/packages/compiler/internal/jsxsrc"
	"github.com/kratejs/krate/packages/compiler/internal/lexer"
	"github.com/kratejs/krate/packages/compiler/internal/markdown"
	"github.com/kratejs/krate/packages/compiler/internal/motionjsx"
	"github.com/kratejs/krate/packages/compiler/internal/parser"
	"github.com/kratejs/krate/packages/compiler/internal/resolver"
	"github.com/kratejs/krate/packages/compiler/internal/scene3d"
	"github.com/kratejs/krate/packages/compiler/internal/scene3d/matc"
	"github.com/kratejs/krate/packages/compiler/internal/sitepath"
	"github.com/kratejs/krate/packages/compiler/internal/tsstrip"
)

type Module struct {
	Path           string
	Program        *ast.Program
	Imports        []string
	IsEntry        bool
	IsCSS          bool
	IsExternal     bool
	ComponentClass ComponentClass // server, runtime, or client component
	SourceCode     string         // raw source for directive scanning
	// Rewritable is true when a per-bundle rewrite pass (CSS-module refs, asset
	// imports, workers, dynamic imports) may mutate this module's AST. Such
	// modules are never shared via the parse cache (the rewrites are not
	// idempotent), so caching stays safe for the rewrite-free majority.
	Rewritable bool
	// Diagnostics are coded warnings from the React rewrite (for example a
	// dependency array the compiler cannot resolve).
	Diagnostics []diag.Diagnostic
}

// moduleNeedsRewrite reports whether any per-bundle rewrite pass could touch a
// module with this source/import set. Conservative: false negatives would leave
// a rewrite unapplied, so the checks bias toward "true".
func moduleNeedsRewrite(src string, imports []string) bool {
	if strings.Contains(src, "Worker") || strings.Contains(src, "import(") {
		return true
	}
	for _, imp := range imports {
		if assetExtensions[strings.ToLower(filepath.Ext(imp))] {
			return true
		}
		if strings.HasSuffix(imp, ".module.css") {
			return true
		}
		if isDataImport(imp) {
			return true
		}
	}
	return false
}

type CSSModuleInfo struct {
	deps         []cssDep
	ResolvedPath string
	ScopedCSS    string
	Mappings     map[string]string
}

type Bundle struct {
	EntryPath  string
	Modules    []*Module
	CSS        string
	CSSModules map[string]*CSSModuleInfo
	// CSSDeps are the files the page's CSS was built from beyond its modules:
	// @import targets, url() assets and composes sources.
	CSSDeps        []string
	MarkdownDeps   []string          // local image paths, including unresolved files
	AssetFiles     map[string]string // resolved source path -> hashed site URL (/assets/...)
	WorkerFiles    map[string]string // worker source path -> hashed site URL (/workers/...)
	WorkerEsm      map[string]bool   // worker source path -> true when built with `type: 'module'`
	DynImportFiles map[string]string // dynamic-import source path -> hashed site URL (/chunks/...)
	// DynImportSites lists the modules that import each DynImportFiles source.
	DynImportSites map[string][]string
	Frontmatter    map[string]any    // .mdx frontmatter, if any
	ActionImports  map[string]string // local binding -> server-action URL
	// syncActionErrs are inline actions that capture values in a component
	// that is not async; see SyncActionError.
	syncActionErrs []error
	// Resolver resolves imports with the build's tsconfig path aliases, for
	// code that walks the module graph after bundling.
	Resolver *ImportResolver
}

// SyncActionError reports the first inline "use server" function that captures
// a value in a component that is not async (KR7001). That is fine when the
// page renders per request, where the value is sealed; a caller that bakes the
// bundle into prerendered HTML must raise it.
func (b *Bundle) SyncActionError() error {
	if len(b.syncActionErrs) == 0 {
		return nil
	}
	return b.syncActionErrs[0]
}

type Bundler struct {
	inputs            map[string]string
	onInputs          func(map[string]string)
	root              string
	srcLocs           bool
	seen              map[string]bool
	order             []*Module
	css               []string
	cssSrc            []string // source file of each css entry
	cssModules        map[string]*CSSModuleInfo
	cssDeps           map[string]bool
	markdownDeps      map[string]bool
	assets            map[string]string // resolved source path -> hashed site URL
	workers           map[string]string // worker source path -> hashed site URL (/workers/...)
	workerEsm         map[string]bool   // worker source path -> built as ES module
	dynImports        map[string]string // dynamic-import source path -> hashed site URL (/chunks/...)
	dynSites          map[string][]string
	frontmatter       map[string]any // from .mdx frontmatter
	actionModules     map[string]map[string]string
	actionBasePath    string
	actionImports     map[string]string
	actionErr         error
	syncActionErrs    []error
	pathAliases       []pathAlias
	tsBaseDir         string
	baseURL           string
	matc              matc.Options
	serverComponents  []string
	runtimeComponents []string
	serverDirs        []string
	runtimeDirs       []string

	// readLock, when set, holds a shared cached program against the
	// builder's in-place transforms while the bundler copies it.
	readLock func(*ast.Program) func()

	// virtualModules maps a bare import specifier (e.g. "krate/content") to a
	// generated file path on disk. Krate codegens these (content collections,
	// route manifests) so pages can import build-time data without a real
	// package on disk.
	virtualModules map[string]string

	// cache memoizes per-file parse results. Shared across bundles in a build
	// so shared modules are parsed once instead of once per page. May be nil.
	cache *ModuleCache

	// reactModules memoizes, per bundle, which project modules are lowered
	// like React source (hook_modules.go).
	reactModules   map[string]reactHookModule
	reactModulesMu sync.Mutex
	// tsOpts are the tsconfig options used when stripping TypeScript.
	tsOpts tsstrip.Options

	// overlays replaces the source of the modules at these absolute paths
	// (native builds: host module stubs and UI modules with their inline host
	// functions split out). Nil for a web build.
	overlays map[string]string

	// dev selects development export conditions.
	dev bool

	// twImports controls how `@import "tailwindcss"` is treated in CSS.
	twImports css.TailwindImportMode
	// cssImportRoots are the configured extra directories CSS may import from.
	cssImportRoots []string
	wsRootOnce     sync.Once
	wsRoot         string

	// mdCfg is the markdown configuration for .md/.mdx modules. The zero
	// value (mdSet false) means markdown.DefaultConfig().
	mdCfg markdown.Config
	mdSet bool
	// mdBase is the site base path prefixed to image URLs found in markdown.
	mdBase string
	// urlBase is the site base path prefixed to the URLs written into code:
	// imported assets, workers and dynamic import chunks. b.assets, b.workers
	// and b.dynImports keep the unprefixed form, which is also the path of the
	// file under the output directory.
	urlBase string
}

// SetMarkdownBasePath sets the site base path prepended to relative images
// that markdown files reference.
func (b *Bundler) SetMarkdownBasePath(base string) { b.mdBase = base }

// SetURLBasePath sets the site base path prepended to asset, worker and chunk
// URLs emitted into code.
func (b *Bundler) SetURLBasePath(base string) { b.urlBase = base }

// SetScene3DMatc overrides how <shaderMaterial> sources are compiled (the
// matc location, download host and environment). The zero value uses the
// process environment.
func (b *Bundler) SetScene3DMatc(o matc.Options) { b.matc = o }

// scene3dVersion is the Filament release the packaged and generated materials
// are compiled for.
func (b *Bundler) scene3dVersion() string {
	if b.matc.Version != "" {
		return b.matc.Version
	}
	return matc.FilamentVersion
}

// scene3dMaterialsURL is the site directory (without the base path) of every
// .filamat. The Filament version is in the path because a .filamat is only
// valid for the engine release that compiled it.
func (b *Bundler) scene3dMaterialsURL() string {
	return "/assets/3d/materials-" + b.scene3dVersion()
}

// scene3dShader compiles a generated Filament material source with matc into
// the project's build cache and registers the .filamat as a site asset. The
// cache is per Filament version.
func (b *Bundler) scene3dShader(mat []byte) (string, error) {
	dir := filepath.Join(b.root, ".krate", "cache", "3d", b.scene3dVersion())
	path, _, err := b.matc.Compile(context.Background(), mat, dir)
	if err != nil {
		return "", err
	}
	url := b.scene3dMaterialsURL() + "/" + filepath.Base(path)
	b.assets[path] = url
	return sitepath.Join(b.urlBase, url), nil
}

// scene3dAssets copies the engine files a scene loads at run time into the
// site: filament.js and filament.wasm from the app's own filament package (so
// no bundler resolves the engine) and the packaged .filamat uber-materials
// from @krate/3d. Nothing is embedded in the krate binary.
func (b *Bundler) scene3dAssets() (scene3d.Assets, error) {
	var out scene3d.Assets
	entry := resolver.NodeModule(b.root, "filament")
	pkgDir := resolver.PackageDirOf(entry)
	if entry == "" || pkgDir == "" {
		return out, errors.New("the `filament` package is not installed: @krate/3d needs filament.js and filament.wasm from it")
	}
	js, wasm := filepath.Join(pkgDir, "filament.js"), filepath.Join(pkgDir, "filament.wasm")
	for _, f := range []string{js, wasm} {
		if !resolver.Exists(f) {
			return out, errors.New("the installed `filament` package has no " + filepath.Base(f))
		}
	}
	version := ""
	if data, err := os.ReadFile(filepath.Join(pkgDir, "package.json")); err == nil {
		var pj struct {
			Version string `json:"version"`
		}
		if json.Unmarshal(data, &pj) == nil {
			version = pj.Version
		}
	}
	if want := b.scene3dVersion(); version != "" && version != want {
		return out, errors.New("the installed `filament` package is " + version + " but the packaged materials are built for " + want)
	}
	if version == "" {
		version = b.scene3dVersion()
	}
	dir := "/assets/3d/filament-" + version
	b.assets[js] = dir + "/filament.js"
	b.assets[wasm] = dir + "/filament.wasm"
	out.FilamentURL = sitepath.Join(b.urlBase, dir+"/filament.js")

	mats := resolver.NodeModule(b.root, "@krate/3d")
	if matDir := resolver.PackageDirOf(mats); matDir != "" {
		files, _ := filepath.Glob(filepath.Join(matDir, "materials", "*.filamat"))
		for _, f := range files {
			b.assets[f] = b.scene3dMaterialsURL() + "/" + filepath.Base(f)
		}
		if len(files) > 0 {
			out.MaterialBase = sitepath.Join(b.urlBase, b.scene3dMaterialsURL())
		}
	}
	return out, nil
}

// SetMarkdownConfig sets the markdown options used when compiling .md and
// .mdx modules (page-level and imported).
func (b *Bundler) SetMarkdownConfig(cfg markdown.Config) {
	b.mdCfg = cfg
	b.mdSet = true
}

func (b *Bundler) markdownConfig() markdown.Config {
	if b.mdSet {
		return b.mdCfg
	}
	return markdown.DefaultConfig()
}

// SetDevMode picks the development or production package.json export
// conditions used to resolve npm packages.
func (b *Bundler) SetDevMode(dev bool) { b.dev = dev }

// SetSourceLocations turns dev source locations on: the project's own JSX
// is annotated with data-krate-src (see internal/jsxsrc). Dev builds only.
func (b *Bundler) SetSourceLocations(on bool) { b.srcLocs = on }

func (b *Bundler) conditions() resolver.Conditions { return resolver.ClientConditions(b.dev) }

// SetTailwindImports configures the handling of Tailwind package imports.
func (b *Bundler) SetTailwindImports(m css.TailwindImportMode) { b.twImports = m }

// SetTSOptions configures how TypeScript sources are lowered (decorators,
// class-field semantics) before parsing.
func (b *Bundler) SetTSOptions(opts tsstrip.Options) { b.tsOpts = opts }

// parseError keeps each diagnostic addressable while printing them together.
type parseError struct {
	summary string
	errs    []error
}

func (e *parseError) Error() string   { return e.summary }
func (e *parseError) Unwrap() []error { return e.errs }

// SetModuleCache attaches a shared parse cache. A nil cache disables caching.
func (b *Bundler) SetModuleCache(c *ModuleCache) {
	b.cache = c
}

// assetExtensions are file extensions that get copied to /assets/ with a
// content-hashed name and replaced by their URL string wherever imported.
var assetExtensions = map[string]bool{
	".png": true, ".jpg": true, ".jpeg": true, ".gif": true, ".webp": true,
	".avif": true, ".svg": true, ".ico": true, ".bmp": true,
	".wasm": true, ".glb": true, ".gltf": true, ".obj": true, ".mtl": true,
	".bin": true, ".hdr": true, ".exr": true,
	".mp4": true, ".webm": true, ".ogv": true, ".mp3": true, ".wav": true,
	".ogg": true, ".flac": true,
	".woff": true, ".woff2": true, ".ttf": true, ".otf": true, ".eot": true,
}

// IsAssetFile reports whether an import of path is a copied asset whose
// import value is its hashed URL.
func IsAssetFile(path string) bool {
	return assetExtensions[strings.ToLower(filepath.Ext(path))]
}

// AssetURL is the site URL (without a base path) a page bundle gives the asset
// file named base with contents data.
func AssetURL(base string, data []byte) string {
	ext := filepath.Ext(base)
	return "/assets/" + strings.TrimSuffix(base, ext) + "-" + hashBytes(data) + ext
}

// pathAlias is an internal representation of a TypeScript path alias.
type pathAlias struct {
	prefix  string
	targets []string
}

// SetProgramReadLock sets the function that holds a cached program against
// concurrent in-place transforms (the builder's per-program lock) while the
// bundler reads all of it; it returns the unlock function.
func (b *Bundler) SetProgramReadLock(f func(*ast.Program) func()) { b.readLock = f }

func New(root string) *Bundler {
	return &Bundler{
		root:           root,
		seen:           make(map[string]bool),
		assets:         make(map[string]string),
		workers:        make(map[string]string),
		workerEsm:      make(map[string]bool),
		dynImports:     make(map[string]string),
		dynSites:       make(map[string][]string),
		virtualModules: make(map[string]string),
		cache:          NewModuleCache(),
	}
}

// SetVirtualModules maps bare import specifiers to generated files on disk.
// The bundler resolves these before node_modules so codegen'd modules such as
// `krate/content` can be imported by pages.
func (b *Bundler) SetVirtualModules(mods map[string]string) {
	if b.virtualModules == nil {
		b.virtualModules = make(map[string]string)
	}
	for spec, path := range mods {
		b.virtualModules[spec] = path
	}
}

// SetSourceOverlays makes the bundler read the source of the module at an
// absolute path from src instead of from disk. Overlaid modules bypass the
// parse cache. A nil map (the default) leaves the bundler unchanged.
func (b *Bundler) SetSourceOverlays(src map[string]string) {
	b.overlays = nil
	if len(src) == 0 {
		return
	}
	b.overlays = make(map[string]string, len(src))
	for p, s := range src {
		b.overlays[filepath.Clean(p)] = s
	}
}

// SetPathAliases configures TypeScript path alias resolution.
// prefixes and targets are parallel slices: prefixes[i] maps to targets[i].
func (b *Bundler) SetPathAliases(prefixes []string, targets [][]string, tsBaseDir string) {
	b.tsBaseDir = tsBaseDir
	b.pathAliases = buildPathAliases(prefixes, targets)
}

// SetBaseURL sets tsconfig compilerOptions.baseUrl (absolute). A bare import
// that node_modules cannot satisfy is then tried as a path under it.
func (b *Bundler) SetBaseURL(dir string) { b.baseURL = dir }

// SetServerComponents configures the server component name lists and directory
// lists for classification. Components in serverDirs are treated as @server,
// components in runtimeDirs are treated as @runtime.
func (b *Bundler) SetServerComponents(server []string, runtime []string, serverDirs []string, runtimeDirs []string) {
	b.serverComponents = server
	b.runtimeComponents = runtime
	b.serverDirs = serverDirs
	b.runtimeDirs = runtimeDirs
}

// resolverCacheEnabled gates the filesystem/import resolution memo. Set
// KRATE_NO_RESOLVER_CACHE to disable it (used to A/B resolver caching).
var resolverCacheEnabled = os.Getenv("KRATE_NO_RESOLVER_CACHE") == ""

// fileExists reports whether path exists, memoizing os.Stat results on the
// shared build cache so repeated probes (extension guessing, node_modules
// walks) don't re-hit the filesystem across pages.
func (b *Bundler) fileExists(path string) bool {
	if b.cache == nil || !resolverCacheEnabled {
		return resolver.Exists(path)
	}
	if v, ok := b.cache.res.existsResult(path); ok {
		return v
	}
	v := resolver.Exists(path)
	b.cache.res.putExists(path, v)
	return v
}

// resolveImportForModule resolves an import, checking virtual modules and path
// aliases first. Results are memoized per (importer dir, specifier) on the
// shared build cache, so the same import from the same directory (very common
// across pages) does no filesystem work after the first resolution.
func (b *Bundler) resolveImportForModule(importer, imp string) string {
	if b.cache == nil || !resolverCacheEnabled {
		return b.resolveImportForModuleUncached(importer, imp)
	}
	key := filepath.Dir(importer) + "\x00" + imp
	if v, ok := b.cache.res.importResult(key); ok {
		return v
	}
	v := b.resolveImportForModuleUncached(importer, imp)
	b.cache.res.putImport(key, v)
	return v
}

// Resolve resolves an import specifier the way the bundler does (virtual
// modules, relative paths, tsconfig path aliases, and krate/* packages),
// returning "" when it cannot be resolved. Exposed so in-process evaluation
// (e.g. generateStaticParams) shares the bundler's resolution rules.
func (b *Bundler) Resolve(importer, spec string) string {
	return b.resolveImportForModule(importer, spec)
}

// ResolveForNode is Resolve for code that runs under Node, Bun or Deno: a
// package found in node_modules resolves with the server conditions, so a
// package with a `browser` entry (node-abort-controller's browser.js throws
// without a window) loads its Node entry, as it would when the server runs it.
func (b *Bundler) ResolveForNode(importer, spec string) string {
	p := b.Resolve(importer, spec)
	if p == "" || !inNodeModules(p) || !isBareSpecifier(spec) || reactCompatSpecifier(spec) != "" {
		return p
	}
	if len(b.pathAliases) > 0 && b.tsBaseDir != "" && resolvePathAlias(spec, b.pathAliases, b.tsBaseDir, b.fileExists) != "" {
		return p
	}
	if q := resolver.NodeModuleWith(filepath.Dir(importer), spec, resolver.ServerConditions(b.dev)); q != "" {
		return q
	}
	return p
}

func (b *Bundler) resolveImportForModuleUncached(importer, imp string) string {
	if b.virtualModules != nil {
		if path, ok := b.virtualModules[imp]; ok {
			return path
		}
	}
	// React ecosystem imports resolve to Krate's compatibility runtime. React
	// source hooks/JSX are lowered by RewriteReact; this catches imports that
	// survive that pass (react-dom, react/jsx-runtime in compiled packages).
	if compat := reactCompatSpecifier(imp); compat != "" {
		if p := resolver.NodeModule(filepath.Dir(importer), compat); p != "" {
			return p
		}
	}
	// tsconfig paths win over node_modules, as in tsc.
	if len(b.pathAliases) > 0 && b.tsBaseDir != "" {
		if resolved := resolvePathAlias(imp, b.pathAliases, b.tsBaseDir, b.fileExists); resolved != "" {
			return resolved
		}
	}
	resolved := resolveImport(importer, imp, b.fileExists, b.conditions())
	if resolved == "" && b.baseURL != "" && isBareSpecifier(imp) {
		// baseUrl without a matching paths entry: tsc resolves non-relative
		// specifiers against it. node_modules wins here, so an installed
		// package is never shadowed by a same-named folder.
		resolved = resolveFileOrDir(filepath.Join(b.baseURL, filepath.FromSlash(imp)), b.fileExists)
	}
	return resolved
}

// isBareSpecifier reports whether imp names a package or baseUrl-relative path
// (not relative, absolute, a URL, or a #subpath import).
func isBareSpecifier(imp string) bool {
	return imp != "" && !strings.HasPrefix(imp, ".") && !strings.HasPrefix(imp, "/") &&
		!strings.HasPrefix(imp, "#") && !strings.Contains(imp, ":")
}

// matchesPathAlias reports whether imp matches a configured tsconfig paths
// pattern, so a miss is reported as a broken alias rather than a missing
// package.
func (b *Bundler) matchesPathAlias(imp string) (string, bool) {
	for _, a := range b.pathAliases {
		if strings.HasSuffix(a.prefix, "/*") {
			base := strings.TrimSuffix(a.prefix, "/*")
			if imp == base || strings.HasPrefix(imp, base+"/") {
				return a.prefix, true
			}
		} else if imp == a.prefix {
			return a.prefix, true
		}
	}
	return "", false
}

// unresolvedImportError builds the diagnostic for an import in mod that no
// resolution rule could satisfy. It returns nil for imports that are handled
// elsewhere (compat runtime specifiers) or that live in third-party code,
// which cannot act on the hint.
func (b *Bundler) unresolvedImportError(mod *Module, imp string) error {
	if mod.IsExternal || mod.Program == nil {
		return nil
	}
	if resolver.IsCompiledDependency(mod.Path) {
		return nil
	}
	if reactCompatSpecifier(imp) != "" || resolver.IsNodeBuiltin(imp) || strings.HasPrefix(imp, "cloudflare:") {
		return nil
	}
	// The client runtime is shipped by the compiler (window globals), so its
	// package need not be installed for a page to build.
	// server-only / client-only are marker packages enforced by the build's
	// client-boundary check, not modules to load.
	if imp == "server-only" || imp == "client-only" {
		return nil
	}
	if imp == "@krate/runtime" || strings.HasPrefix(imp, "@krate/runtime/") {
		return nil
	}
	var pos ast.Pos
	for _, stmt := range mod.Program.Body {
		switch st := stmt.(type) {
		case *ast.ImportStmt:
			if strings.Trim(st.Source, "\"'") == imp {
				pos = st.Position
			}
		case *ast.ExportStmt:
			if strings.Trim(st.ReexportSource, "\"'") == imp {
				pos = st.Position
			}
		}
		if pos.Line > 0 {
			break
		}
	}
	d := diag.Diagnostic{File: mod.Path, Line: pos.Line, Col: pos.Col}
	if mod.SourceCode != "" && pos.Line > 0 {
		lines := strings.Split(mod.SourceCode, "\n")
		if pos.Line <= len(lines) {
			d.Source = strings.TrimRight(lines[pos.Line-1], "\r")
		}
	}
	switch {
	case strings.HasPrefix(imp, ".") || strings.HasPrefix(imp, "/"):
		d.Message = "cannot resolve import " + strconv.Quote(imp)
		d.Hint = "no file matches that path relative to " + filepath.Base(filepath.Dir(mod.Path)) + "/ (tried .tsx, .ts, .jsx, .js, .css, .json and index files); check the spelling and the file extension"
	default:
		if prefix, ok := b.matchesPathAlias(imp); ok {
			d.Message = "cannot resolve import " + strconv.Quote(imp) + " (matched tsconfig path alias " + strconv.Quote(prefix) + ")"
			d.Hint = "no file exists at the alias target; targets resolve relative to compilerOptions.baseUrl (" + b.tsBaseDir + "). If baseUrl is \"./src\" and the targets also start with ./src/, run `krate fix --apply` to set baseUrl to \".\""
		} else if imp == "krate/content" || imp == "@krate/content" {
			d.Message = "cannot resolve import " + strconv.Quote(imp) + ": no content collections are configured"
			d.Hint = "declare one under content: in krate.config.ts, such as content: defineContent({ blog: { dir: \"src/content/blog\" } })"
		} else {
			d.Message = "cannot resolve import " + strconv.Quote(imp) + ": package is not installed"
			d.Hint = "install it with `pnpm add " + packageNameOf(imp) + "`, or fix the import if it is a typo or a missing tsconfig paths alias"
		}
	}
	return d
}

func packageNameOf(spec string) string {
	parts := strings.Split(spec, "/")
	if strings.HasPrefix(spec, "@") && len(parts) >= 2 {
		return parts[0] + "/" + parts[1]
	}
	return parts[0]
}

func (b *Bundler) Bundle(entry string) (*Bundle, error) {
	b.seen = make(map[string]bool)
	b.inputs = nil
	b.order = nil
	b.css = nil
	b.cssSrc = nil
	b.cssModules = make(map[string]*CSSModuleInfo)
	b.cssDeps = make(map[string]bool)
	b.markdownDeps = nil
	b.frontmatter = nil
	b.actionImports = make(map[string]string)
	b.actionErr = nil
	b.syncActionErrs = nil
	b.reactModules = nil

	err := b.resolveModule(entry, true)
	if err != nil {
		return nil, err
	}
	b.isolatePrivateNames()
	b.pruneSideEffectFreeCSS()

	// Rewrite CSS module member expressions (styles.card) to their hashed
	// literal values now that all modules are resolved. Without this, both the
	// SSR HTML and the hydration JS reference the undefined `styles` import at
	// runtime (class bindings degrade to data-kattr-class markers that throw
	// "styles is not defined").
	b.rewriteCSSModuleRefs()

	// Inline JSON, ?raw and ?url imports as module constants so SSR text and
	// hydration code both see the values.
	if err := b.rewriteDataImports(); err != nil {
		return nil, err
	}

	// Rewrite asset imports (`import logo from './logo.png'`) to their hashed
	// site URL literal so both SSR HTML and hydration JS use the copied file.
	b.rewriteAssetImportRefs()

	// Rewrite `new Worker('./x.ts')` (and `new Worker(new URL(..., import.meta.url))`)
	// to the hashed /workers/... URL the worker is emitted at.
	b.rewriteWorkerRefs()

	// Rewrite `import('./x.ts')` to the hashed /chunks/... URL the module is
	// emitted at, so dynamic imports are reachable in the built site instead of
	// pointing at a stray source file.
	b.rewriteDynamicImportRefs()

	if b.actionErr != nil {
		return nil, b.actionErr
	}
	if err := b.CheckCompositionRules(); err != nil {
		return nil, err
	}

	if b.onInputs != nil {
		b.onInputs(b.inputs)
	}
	return &Bundle{
		EntryPath:      entry,
		Modules:        b.order,
		CSS:            b.pageCSS(),
		CSSModules:     b.cssModules,
		CSSDeps:        sortedKeys(b.cssDeps),
		MarkdownDeps:   sortedKeys(b.markdownDeps),
		AssetFiles:     b.assets,
		WorkerFiles:    b.workers,
		WorkerEsm:      b.workerEsm,
		DynImportFiles: b.dynImports,
		DynImportSites: b.dynSites,
		Frontmatter:    b.frontmatter,
		ActionImports:  b.actionImports,
		syncActionErrs: b.syncActionErrs,
		Resolver:       b.ImportResolver(),
	}, nil
}

// resolveModuleImports resolves and loads every import of mod. An import no
// rule can resolve is a build error located at the import statement.
func (b *Bundler) resolveModuleImports(mod *Module) error {
	if err := b.checkRuntimeImports(mod); err != nil {
		return err
	}
	if err := b.checkNamedImports(mod); err != nil {
		return err
	}
	for _, imp := range mod.Imports {
		if err := checkUnsupportedStylesheet(mod, imp); err != nil {
			return err
		}
		if base, query, ok := splitImportQuery(imp); ok {
			if err := b.resolveQueryImport(mod, imp, base, query); err != nil {
				return err
			}
			continue
		}
		resolved := b.resolveImportForModule(mod.Path, imp)
		if resolved == "" {
			if err := b.unresolvedImportError(mod, imp); err != nil {
				return err
			}
			continue
		}
		if err := checkVendorField(mod, imp, resolved); err != nil {
			return err
		}
		if err := b.resolveModule(resolved, false); err != nil {
			return err
		}
	}
	return nil
}

func (b *Bundler) resolveModule(path string, isEntry bool) error {
	abs := path
	if !filepath.IsAbs(path) {
		abs = filepath.Join(b.root, path)
	}
	abs = filepath.Clean(abs)

	isExternalPkg := !filepath.IsAbs(path) && !b.fileExists(filepath.Join(b.root, path))

	seenKey := abs
	if isExternalPkg {
		seenKey = path
	}

	if b.seen[seenKey] {
		return nil
	}
	b.seen[seenKey] = true

	if !filepath.IsAbs(path) {
		abs = filepath.Join(b.root, path)
	}

	// Stat once so cached entries can be validated cheaply.
	var mtime time.Time
	var size int64
	statOK := false
	if !isExternalPkg {
		if s := resolver.StatPath(abs); s.Exists && !s.IsDir {
			mtime, size, statOK = s.Mtime, s.Size, true
		}
	}

	switch {
	case strings.HasSuffix(path, ".css"):
		return b.resolveCSSModule(path, abs, mtime, size, statOK)
	case strings.HasSuffix(path, ".json"):
		return b.resolveJSONModule(path, abs, mtime, size, statOK, isEntry)
	case strings.HasSuffix(path, ".md"), strings.HasSuffix(path, ".mdx"):
		return b.resolveMarkdownModule(path, abs, mtime, size, statOK, isEntry)
	}

	// A native build replaces an imported .go file with the generated stub
	// module (see SetSourceOverlays); the overlay is parsed as JavaScript.
	if _, ok := b.overlays[abs]; ok && strings.EqualFold(filepath.Ext(path), ".go") {
		return b.resolveTSXModule(path, abs, mtime, size, statOK, isEntry)
	}

	if !isSourceExt(path) {
		if assetExtensions[strings.ToLower(filepath.Ext(path))] {
			return b.resolveAssetModule(path, abs, mtime, size, statOK)
		}
		b.order = append(b.order, &Module{Path: path, IsExternal: true})
		return nil
	}

	// The krate client runtime is provided at runtime by the shared chunk
	// (its exports - createSignal, h, initRouter, etc. - are window globals).
	// Its AST is never referenced by the compiler's emitted code, so skip
	// reading/lexing/parsing it entirely.
	if isKrateRuntime(abs) {
		b.order = append(b.order, &Module{Path: path, IsExternal: true})
		return nil
	}

	if err := b.resolveTSXModule(path, abs, mtime, size, statOK, isEntry); err != nil {
		// A compiled dependency that Krate's TSX parser cannot read is kept as an
		// opaque external module. Its components are mounted at runtime (see the
		// build's external-component bundling), so a parser gap in a third-party
		// package must not fail the whole page.
		if !isEntry && resolver.IsCompiledDependency(abs) {
			b.order = append(b.order, &Module{Path: path, IsExternal: true})
			return nil
		}
		return err
	}
	return nil
}

// isSourceExt reports whether a path is a JS/TS source file the bundler parses.
func isSourceExt(path string) bool {
	switch strings.ToLower(filepath.Ext(path)) {
	case ".tsx", ".ts", ".mts", ".cts", ".jsx", ".js", ".mjs", ".cjs":
		return true
	}
	return false
}

func (b *Bundler) resolveJSONModule(path, abs string, mtime time.Time, size int64, statOK bool, isEntry bool) error {
	cacheable := statOK && !isEntry
	if cacheable {
		if e, ok := b.cache.getProgram(abs, mtime, size); ok {
			b.noteCachedInput(abs, e.hash, e.deps)
			mod := &Module{Path: path, Program: e.program, IsEntry: isEntry}
			mod.Imports = append([]string(nil), e.imports...)
			b.order = append(b.order, mod)
			if err := b.resolveModuleImports(mod); err != nil {
				return err
			}
			return nil
		}
	}
	data, err := b.readInput(abs)
	if err != nil {
		return fmt.Errorf("reading %s: %w", path, err)
	}
	prog, jerr := jsonToAST(data)
	if jerr != nil {
		return jsonDiagnostic(path, data, jerr)
	}
	mod := &Module{Path: path, Program: prog, IsEntry: isEntry}
	b.collectImports(prog, mod)
	b.order = append(b.order, mod)
	if cacheable {
		b.cache.putProgram(abs, &programEntry{
			hash: b.inputs[abs], mtime: mtime, size: size, program: prog, imports: append([]string(nil), mod.Imports...),
		})
	}
	return b.resolveModuleImports(mod)
}

func (b *Bundler) resolveMarkdownModule(path, abs string, mtime time.Time, size int64, statOK bool, isEntry bool) error {
	if statOK {
		if e, ok := b.cache.getProgram(abs, mtime, size); ok && e.srcLocs == b.srcLocs {
			b.noteCachedInput(abs, e.hash, e.deps)
			if len(e.frontmatter) > 0 {
				b.frontmatter = e.frontmatter
			}
			mod := &Module{Path: path, Program: e.program, IsEntry: isEntry}
			mod.Imports = append([]string(nil), e.imports...)
			b.order = append(b.order, mod)
			if err := b.resolveModuleImports(mod); err != nil {
				return err
			}
			return nil
		}
	}

	data, err := b.readInput(abs)
	if err != nil {
		return fmt.Errorf("reading %s: %w", path, err)
	}
	src := string(data)
	mcfg := b.markdownConfig()
	mdImages := 0
	mcfg.ImageURL = markdown.TrackedLocalImageResolver(b.root, abs, b.mdBase, func(imgAbs, siteURL, digest string) {
		if b.markdownDeps == nil {
			b.markdownDeps = make(map[string]bool)
		}
		b.markdownDeps[imgAbs] = true
		b.noteInput(imgAbs, digest)
		if siteURL != "" {
			b.assets[imgAbs] = siteURL
		}
		mdImages++
	})
	mcfg.LinkURL = markdown.RootLinkResolver(b.mdBase)
	mdOpts := markdown.Options{MDX: strings.HasSuffix(abs, ".mdx")}
	if b.srcLocs {
		mdOpts.SourcePath, _ = jsxsrc.RelPath(b.root, abs)
	}
	compiled := markdown.Compile(src, mcfg, mdOpts)
	for _, d := range compiled.Diags {
		if !d.Warning {
			return fmt.Errorf("%s:%d:%d: %s (hint: %s)", path, d.Line, d.Col, d.Msg, d.Hint)
		}
	}
	if len(compiled.Frontmatter) > 0 {
		b.frontmatter = compiled.Frontmatter
	}
	result := &markdown.MDXResult{Frontmatter: compiled.Frontmatter}
	tsxSource := generateMDXBundleTSX(path, compiled, mcfg, b.Resolve(abs, codeBlockCSS) != "")

	tokens := lexer.New(tsxSource).Tokenize()
	p := parser.New(tokens)
	p.Filename = path
	prog := p.ParseProgram()
	if errs := p.Errors(); len(errs) > 0 {
		// The parser saw generated code. Positions that fall on a tag or
		// expression of the document are mapped back to the .mdx source.
		if mapped, exact := mapMDXDiagnostics(path, src, tsxSource, compiled.Uses, errs); mapped != "" {
			if exact {
				return fmt.Errorf("the compiled markdown is not valid JSX (check that every JSX tag is closed and nested properly, and put a blank line between a JSX tag and a block it wraps):\n%s", mapped)
			}
			return fmt.Errorf("the compiled markdown is not valid JSX (positions are near the tag or expression named, not exact; check that every JSX tag is closed and nested properly, and put a blank line between a JSX tag and a block it wraps):\n%s", mapped)
		}
		return fmt.Errorf("%s: the compiled markdown is not valid JSX (line:col below refer to the generated code, not this file; check that every JSX tag is closed and nested properly, and put a blank line between a JSX tag and a block it wraps): %s", path, parser.FormatDiagnostics(errs))
	}
	RewriteReact(prog)

	mod := &Module{Path: path, Program: prog, IsEntry: isEntry}
	b.collectImports(prog, mod)
	mod.Rewritable = moduleNeedsRewrite(tsxSource, mod.Imports)
	b.order = append(b.order, mod)
	// A page that references local images is not cached: the cache keys on the
	// markdown file alone, so a changed image would keep its old hashed URL.
	if statOK && !mod.Rewritable && mdImages == 0 {
		b.cache.putProgram(abs, &programEntry{
			hash: b.inputs[abs], mtime: mtime, size: size, program: prog,
			imports: append([]string(nil), mod.Imports...), frontmatter: result.Frontmatter,
			srcLocs: b.srcLocs,
		})
	}
	return b.resolveModuleImports(mod)
}

func (b *Bundler) resolveAssetModule(path, abs string, mtime time.Time, size int64, statOK bool) error {
	if statOK {
		if e, ok := b.cache.getAsset(abs, mtime, size); ok {
			b.noteInput(abs, e.hash)
			b.assets[abs] = e.url
			b.order = append(b.order, &Module{Path: path, IsExternal: true})
			return nil
		}
	}
	data, err := b.readInput(abs)
	if err != nil {
		return fmt.Errorf("reading %s: %w", path, err)
	}
	url := AssetURL(filepath.Base(path), data)
	b.assets[abs] = url
	if statOK {
		b.cache.putAsset(abs, &assetEntry{hash: b.inputs[abs], mtime: mtime, size: size, url: url})
	}
	b.order = append(b.order, &Module{Path: path, IsExternal: true})
	return nil
}

// testAfterProgramMiss, when set by a test, runs after a bundle missed abs in
// the module cache and before it claims the parse.
var testAfterProgramMiss func(abs string)

func (b *Bundler) resolveTSXModule(path, abs string, mtime time.Time, size int64, statOK bool, isEntry bool) error {
	// Entry modules are never cached: pages/layouts mutate their own entry AST
	// (plugins may replace it; universal transforms run in place), so sharing an
	// entry program would leak mutations across builds. Shared imports are the
	// hot cost and are cached.
	overlay, overlaid := b.overlays[abs]
	cacheable := statOK && !isEntry && !overlaid
	// endParse ends this bundle's claim on parsing abs, so pages building at
	// once parse a shared module once instead of once each.
	endParse := func() {}
	for cacheable {
		if e, ok := b.cache.getProgram(abs, mtime, size); ok && e.srcLocs == b.srcLocs {
			b.noteCachedInput(abs, e.hash, e.deps)
			mod := &Module{Path: path, Program: e.program, IsEntry: isEntry, SourceCode: e.source, ComponentClass: e.compClass, Diagnostics: e.diags}
			mod.Imports = append([]string(nil), e.imports...)
			b.order = append(b.order, mod)
			if err := b.resolveModuleImports(mod); err != nil {
				return err
			}
			return nil
		}
		if testAfterProgramMiss != nil {
			testAfterProgramMiss(abs)
		}
		if end := b.cache.beginParse(abs); end != nil {
			// Another bundle can have parsed abs and ended its claim between
			// the lookup above and this claim: look again before parsing.
			if e, ok := b.cache.getProgram(abs, mtime, size); ok && e.srcLocs == b.srcLocs {
				end()
				continue
			}
			endParse = end
			break
		}
	}
	defer func() { endParse() }()

	var src string
	if overlaid {
		src = overlay
	} else {
		data, err := b.readInput(abs)
		if err != nil {
			return fmt.Errorf("reading %s: %w", path, err)
		}
		src = string(data)
	}
	// TypeScript is stripped by esbuild first; positions in the AST and in
	// diagnostics refer to the original src. SourceCode stays the original so
	// comment directives (`// @server`) are still seen.
	src, inlineChanged := b.hoistInlineActions(path, abs, src)
	prog, errs := tsstrip.Parse(path, src, b.tsOpts)
	if len(errs) > 0 {
		return &parseError{summary: parser.FormatDiagnostics(errs), errs: errs}
	}
	isolateDecoratorTemps(prog, src)
	if motionjsx.Mentions(src) {
		motionjsx.Rewrite(prog)
	}
	hookDeps := map[string]bool{}
	reactDiags, err := splitReactDiags(rewriteReactDiag(prog, path, src, b.reactSourceLookup(path, hookDeps)))
	if err != nil {
		return err
	}
	lowerDefaultExpressionExport(prog, path)
	reactDiags = append(reactDiags, dedupeJSXAttrs(prog, path, src)...)
	reactDiags = append(reactDiags, emptyBooleanAttrDiags(prog, path, src)...)
	reactDiags = append(reactDiags, renderModuleStateDiags(prog, path, src)...)
	if strings.Contains(filepath.ToSlash(abs), "/node_modules/") {
		// Third-party packages cannot act on these hints; keep builds quiet.
		reactDiags = nil
	}
	_, actionChanged := b.rewriteActionImports(prog, abs)
	actionChanged = actionChanged || inlineChanged
	inApp := !strings.Contains(filepath.ToSlash(abs), "/node_modules/")
	sceneModule := (scene3d.Mentions(src) || scene3d.MentionsThree(src)) && inApp
	if sceneModule && scene3d.Mentions(src) {
		_, sceneDiags, err := scene3d.Rewrite(prog, scene3d.Options{File: path, Source: src, Shader: b.scene3dShader, Assets: b.scene3dAssets})
		if err != nil {
			return err
		}
		reactDiags = append(reactDiags, sceneDiags...)
	}
	if sceneModule && scene3d.MentionsThree(src) {
		scene3d.RewriteThree(prog)
	}

	if err := checkTierConflicts(prog, path, src, b.serverComponents, b.runtimeComponents, b.serverDirs, b.runtimeDirs); err != nil {
		return err
	}
	mod := &Module{Path: path, Program: prog, IsEntry: isEntry, SourceCode: src, Diagnostics: reactDiags}
	mod.ComponentClass = ClassifyComponent(src, path, b.serverComponents, b.runtimeComponents, b.serverDirs, b.runtimeDirs)
	if class, ok := classFromTier(prog.Tier); ok {
		mod.ComponentClass = class
	}
	if !strings.Contains(filepath.ToSlash(abs), "/node_modules/") {
		mod.Diagnostics = append(mod.Diagnostics, b.envReadDiags(path, src, prog, mod.ComponentClass)...)
		reactDiags = mod.Diagnostics
	}
	stubUnexposedEnv(src, prog, mod.ComponentClass)
	if b.srcLocs && inApp {
		if rel, ok := jsxsrc.RelPath(b.root, abs); ok {
			jsxsrc.Annotate(prog, rel)
		}
	}
	b.collectImports(prog, mod)
	// Modules a rewrite pass may mutate are parsed fresh per bundle (never
	// shared), since those rewrites are not idempotent.
	mod.Rewritable = actionChanged || sceneModule || moduleNeedsRewrite(src, mod.Imports)
	b.order = append(b.order, mod)
	if cacheable && !mod.Rewritable {
		b.cache.putProgram(abs, &programEntry{
			hash: b.inputs[abs], mtime: mtime, size: size, program: prog, source: src,
			imports: append([]string(nil), mod.Imports...), compClass: mod.ComponentClass,
			diags: reactDiags, deps: b.snapshotCSSDeps(hookDeps), srcLocs: b.srcLocs,
		})
	}
	// The imports may lead back here: release the claim before them.
	endParse()
	return b.resolveModuleImports(mod)
}

// isKrateRuntime reports whether an absolute path points into the krate client
// runtime package (node_modules/@krate/runtime).
func isKrateRuntime(abs string) bool {
	norm := filepath.ToSlash(abs)
	return strings.Contains(norm, "/node_modules/@krate/runtime/")
}

// reactCompatSpecifier maps a React ecosystem module specifier to Krate's React
// compatibility runtime (a subpath of @krate/runtime). Empty when unrelated.
// React source imports are removed by RewriteReact; this covers imports that
// survive it, notably compiled packages importing react-dom / jsx-runtime.
func reactCompatSpecifier(imp string) string {
	switch imp {
	case "react", "react-dom", "react-dom/client":
		return "@krate/runtime/react"
	case "react/jsx-runtime", "react/jsx-dev-runtime":
		return "@krate/runtime/react/jsx-runtime"
	case "@radix-ui/react-slot":
		// shadcn's `asChild` primitive: compile against Krate's native Slot.
		return "@krate/runtime/slot"
	}
	return ""
}

func (b *Bundler) collectImports(prog *ast.Program, mod *Module) {
	for _, stmt := range prog.Body {
		if imp, ok := stmt.(*ast.ImportStmt); ok {
			src := imp.Source
			if src != "" {
				src = strings.Trim(src, "\"'")
				mod.Imports = append(mod.Imports, src)
			}
		}
		if exp, ok := stmt.(*ast.ExportStmt); ok {
			// Any re-export (`export *`, `export * as`, `export { X } from`)
			// depends on its source module.
			if exp.ReexportSource != "" {
				src := strings.Trim(exp.ReexportSource, "\"'")
				mod.Imports = append(mod.Imports, src)
			}
		}
	}
}

// CompositionError represents a violation of server/client component boundary rules.
type CompositionError struct {
	Importer      string
	Imported      string
	ImportedClass string
}

func (e *CompositionError) Error() string {
	return fmt.Sprintf("composition rule violation: client component %s cannot import %s component %s\n  Hint: Server/runtime components can only be imported by other server/runtime components, or rendered as children via props.",
		e.Importer, e.ImportedClass, e.Imported)
}

// CheckCompositionRules verifies that client components do not import server/runtime components.
// Static components can be freely imported by any tier (they produce no client JS).
func (b *Bundler) CheckCompositionRules() error {
	classMap := make(map[string]ComponentClass)
	for _, mod := range b.order {
		if mod.ComponentClass != ComponentClassClient && mod.ComponentClass != ComponentClassStatic {
			classMap[mod.Path] = mod.ComponentClass
		}
	}

	for _, mod := range b.order {
		// Client and static components cannot import server/runtime components
		if mod.ComponentClass != ComponentClassClient && mod.ComponentClass != ComponentClassStatic {
			continue
		}
		for _, imp := range mod.Imports {
			resolved := b.resolveImportForModule(mod.Path, imp)
			if resolved == "" {
				continue
			}
			if cls, ok := classMap[resolved]; ok {
				return &CompositionError{
					Importer:      mod.Path,
					Imported:      resolved,
					ImportedClass: cls.String(),
				}
			}
		}
	}
	return nil
}

// ResolveImport resolves an import path to an absolute file path. Exported for
// consumers (e.g. the annotator's import-binding resolution) that need the same
// relative/node_modules/index resolution rules the bundler applies.
// resolveMemo is the process-wide resolution memo for callers that don't hold a
// Bundler (the annotator's alias builder). It is reset once per build
// (ResetResolveCache) so cross-build file changes aren't served from a stale
// negative entry; within a build it is shared safely by the build's parallel
// page workers.
var resolveMemo = newResolverMemo()

// ResetResolveCache clears the process-wide resolution memo. Call once per
// build, before bundling.
func ResetResolveCache() {
	resolveMemo.reset()
	realPaths.Clear()
}

func memoizedExists(path string) bool {
	if v, ok := resolveMemo.existsResult(path); ok {
		return v
	}
	v := resolver.Exists(path)
	resolveMemo.putExists(path, v)
	return v
}

// ResolveImport resolves an import without tsconfig path aliases; see
// ImportResolver for callers that need them.
func ResolveImport(importer, imp string) string {
	return (*ImportResolver)(nil).Resolve(importer, imp)
}

// ImportResolver resolves import specifiers for callers that hold no Bundler
// (the annotator follows imports to the module that declares a component, and
// `@/components` is one). It carries one build's tsconfig path aliases, so
// builds of different projects in one process never see each other's aliases.
// The zero value and nil resolve without aliases.
type ImportResolver struct {
	aliases []pathAlias
	baseDir string
}

// ImportResolver returns a resolver for this bundler's path aliases.
func (b *Bundler) ImportResolver() *ImportResolver {
	return &ImportResolver{aliases: b.pathAliases, baseDir: b.tsBaseDir}
}

// NewImportResolver builds a resolver from parallel prefix and target slices
// (the shape SetPathAliases takes) and the aliases' base directory.
func NewImportResolver(prefixes []string, targets [][]string, tsBaseDir string) *ImportResolver {
	return &ImportResolver{aliases: buildPathAliases(prefixes, targets), baseDir: tsBaseDir}
}

// ResolveAlias resolves imp through the tsconfig path aliases only, or returns
// "" when no alias matches or its target does not exist.
func (r *ImportResolver) ResolveAlias(imp string) string {
	if r == nil || len(r.aliases) == 0 || r.baseDir == "" || strings.HasPrefix(imp, ".") {
		return ""
	}
	exists := resolver.Exists
	if resolverCacheEnabled {
		exists = memoizedExists
	}
	return resolvePathAlias(imp, r.aliases, r.baseDir, exists)
}

// Resolve resolves imp as imported from importer, or returns "".
func (r *ImportResolver) Resolve(importer, imp string) string {
	exists := resolver.Exists
	if resolverCacheEnabled {
		exists = memoizedExists
	}
	if r != nil && len(r.aliases) > 0 && r.baseDir != "" && !strings.HasPrefix(imp, ".") {
		if resolved := resolvePathAlias(imp, r.aliases, r.baseDir, exists); resolved != "" {
			return resolved
		}
	}
	if !resolverCacheEnabled {
		return resolveImport(importer, imp, exists, nil)
	}
	key := filepath.Dir(importer) + "\x00" + imp
	if v, ok := resolveMemo.importResult(key); ok {
		return v
	}
	v := resolveImport(importer, imp, exists, nil)
	resolveMemo.putImport(key, v)
	return v
}

func buildPathAliases(prefixes []string, targets [][]string) []pathAlias {
	var out []pathAlias
	for i, prefix := range prefixes {
		if i < len(targets) {
			out = append(out, pathAlias{prefix: prefix, targets: targets[i]})
		}
	}
	return out
}

// resolveImport resolves an import path to an absolute file path. exists is the
// filesystem probe (memoized by the caller's build cache).
func resolveImport(importer, imp string, exists func(string) bool, conds resolver.Conditions) string {
	dir := filepath.Dir(importer)

	if strings.HasPrefix(imp, ".") || strings.HasPrefix(imp, "..") {
		resolved := filepath.Clean(filepath.Join(dir, imp))

		if ts := tsSourceForJSSpecifier(resolved, exists); ts != "" {
			return ts
		}
		return resolveFileOrDir(resolved, exists)
	}

	// Resolve krate/* virtual packages (e.g., krate/components)
	if resolved := resolveKratePackage(dir, imp, exists); resolved != "" {
		return resolved
	}

	if conds == nil {
		conds = resolver.ClientConditions(false)
	}
	if strings.HasPrefix(imp, "#") {
		return resolver.PackageImport(dir, imp, conds)
	}
	return resolver.NodeModuleWith(dir, imp, conds)
}

// tsSourceForJSSpecifier maps a TypeScript ESM import written with a JS
// extension (./util.js, ./x.mjs) to the TS source beside it, as tsc does under
// moduleResolution node16/nodenext/bundler. Returns "" when path has no such
// sibling.
func tsSourceForJSSpecifier(path string, exists func(string) bool) string {
	var alts []string
	switch strings.ToLower(filepath.Ext(path)) {
	case ".js":
		alts = []string{".ts", ".tsx"}
	case ".jsx":
		alts = []string{".tsx"}
	case ".mjs":
		alts = []string{".mts"}
	case ".cjs":
		alts = []string{".cts"}
	default:
		return ""
	}
	stem := strings.TrimSuffix(path, filepath.Ext(path))
	for _, ext := range alts {
		if exists(stem + ext) {
			return stem + ext
		}
	}
	return ""
}

// resolvePathAlias tries to resolve an import using TypeScript path aliases.
// Returns the resolved absolute path, or "" if no alias matched.
func resolvePathAlias(imp string, aliases []pathAlias, tsBaseDir string, exists func(string) bool) string {
	for _, alias := range aliases {
		prefix := alias.prefix
		// Handle wildcard patterns like "@/*"
		if strings.HasSuffix(prefix, "/*") {
			prefixBase := strings.TrimSuffix(prefix, "/*")
			if imp == prefixBase || strings.HasPrefix(imp, prefixBase+"/") {
				suffix := strings.TrimPrefix(imp, prefixBase)
				if suffix == "" {
					suffix = "/"
				}
				for _, target := range alias.targets {
					// Replace * in target with the suffix
					targetPath := strings.Replace(target, "*", suffix, 1)
					if !filepath.IsAbs(targetPath) {
						targetPath = filepath.Join(tsBaseDir, targetPath)
					}
					targetPath = filepath.Clean(targetPath)

					if ts := tsSourceForJSSpecifier(targetPath, exists); ts != "" {
						return ts
					}
					if found := resolveFileOrDir(targetPath, exists); found != "" {
						return found
					}
				}
			}
		} else {
			// Exact match (no wildcard)
			if imp == prefix {
				for _, target := range alias.targets {
					targetPath := target
					if !filepath.IsAbs(targetPath) {
						targetPath = filepath.Join(tsBaseDir, targetPath)
					}
					targetPath = filepath.Clean(targetPath)
					if found := resolveFileOrDir(targetPath, exists); found != "" {
						return found
					}
				}
			}
		}
	}
	return ""
}

// sourceExtensions are the extensions tried, in order, after an extensionless
// path; sourceIndexes are the directory index files.
var (
	sourceExtensions = []string{".tsx", ".ts", ".mts", ".jsx", ".js", ".mjs", ".cjs", ".md", ".mdx", ".css", ".json"}
	sourceIndexes    = []string{"index.tsx", "index.ts", "index.mts", "index.jsx", "index.js", "index.mjs", "index.cjs", "index.md", "index.mdx"}
)

// resolveFileOrDir resolves an extensionless or exact path the way Node and tsc
// do: an exact file first, then the path plus each extension, and only then a
// directory's index file. A directory that shares its stem with a file (Button.tsx
// beside Button/style.css) therefore never shadows the file. Returns "" when
// nothing matches.
func resolveFileOrDir(path string, exists func(string) bool) string {
	isDir := false
	if exists(path) {
		if !resolver.StatPath(path).IsDir {
			return path
		}
		isDir = true
	}
	for _, ext := range sourceExtensions {
		if candidate := path + ext; exists(candidate) {
			return candidate
		}
	}
	if isDir {
		for _, index := range sourceIndexes {
			if candidate := filepath.Join(path, index); exists(candidate) {
				return candidate
			}
		}
	}
	return ""
}

// resolveKratePackage resolves krate/* and @krate/* imports via node_modules.
// Walks up from importerDir looking for node_modules/@krate/{name}/.
func resolveKratePackage(importerDir, imp string, exists func(string) bool) string {
	name := ""
	if strings.HasPrefix(imp, "krate/") {
		name = strings.TrimPrefix(imp, "krate/")
	} else if strings.HasPrefix(imp, "@krate/") {
		name = strings.TrimPrefix(imp, "@krate/")
	}
	if name == "" {
		return ""
	}

	dir := importerDir
	for {
		// Try scoped package: node_modules/@krate/{name}/
		pkgDir := filepath.Join(dir, "node_modules", "@krate", name)
		if resolver.StatPath(pkgDir).Exists {
			candidates := []string{
				filepath.Join(pkgDir, "index.tsx"),
				filepath.Join(pkgDir, "index.ts"),
				filepath.Join(pkgDir, "index.jsx"),
				filepath.Join(pkgDir, "index.js"),
			}
			for _, c := range candidates {
				if exists(c) {
					return c
				}
			}
		}

		parent := filepath.Dir(dir)
		if parent == dir {
			break
		}
		dir = parent
	}
	return ""
}

func fileExists(path string) bool {
	return resolver.Exists(path)
}

// codeBlockCSS is the stylesheet of the code block markup static fences use,
// imported when @krate/components is installed.
const codeBlockCSS = "@krate/components/code.css"

// generateMDXBundleTSX creates a TSX source string from MDX content.
// It preserves import statements and renders JSX blocks as actual JSX elements,
// while markdown content is embedded as template literal strings.
func generateMDXBundleTSX(path string, compiled *markdown.Result, mcfg markdown.Config, codeCSS bool) string {
	imports := compiled.ESM
	segments := compiled.Segments

	var sb strings.Builder
	for _, imp := range imports {
		sb.WriteString(imp)
		sb.WriteString("\n")
	}
	for _, s := range segments {
		if s.JSX != "" && strings.Contains(s.JSX, "frontmatter") {
			sb.WriteString(markdown.FrontmatterDecl(compiled.Frontmatter, compiled.ESM))
			break
		}
	}
	if codeCSS && markdown.HasCodeSegments(segments) {
		// Fences render static; the code block stylesheet still styles them.
		sb.WriteString("import \"" + codeBlockCSS + "\";\n")
	}
	if markdown.HasAsideSegments(segments) {
		sb.WriteString("import { Aside } from \"@krate/components/aside\";\n")
	}
	sb.WriteString("\nexport default function MDXContent() {\n")
	sb.WriteString("  return (\n")
	sb.WriteString("    <>\n")
	sb.WriteString(mdxHeadJSX(compiled.Frontmatter))
	sb.WriteString("    <div class=\"md-content\">\n")

	for _, seg := range segments {
		if seg.HTML != "" {
			jsxHTML := markdown.HTMLToJSX(seg.HTML)
			escaped := escapeBundleTemplateLit(jsxHTML)
			sb.WriteString("      <div dangerouslySetInnerHTML={{__html: `")
			sb.WriteString(escaped)
			sb.WriteString("`}} />\n")
		}
		if seg.JSX != "" {
			sb.WriteString("      ")
			sb.WriteString(seg.JSX)
			sb.WriteString("\n")
		}
		if seg.Code != nil {
			// Fenced code is static HTML, as in content collections: a page
			// that wants a copy button writes <Code> itself.
			sb.WriteString("      <div dangerouslySetInnerHTML={{__html: `")
			sb.WriteString(escapeBundleTemplateLit(markdown.RenderCodeSegment(seg.Code, mcfg)))
			sb.WriteString("`}} />\n")
		}
		if seg.Aside != nil {
			sb.WriteString("      ")
			sb.WriteString(markdown.BuildAsideJSX(seg.Aside))
			sb.WriteString("\n")
		}
	}

	sb.WriteString("    </div>\n")
	sb.WriteString("    </>\n")
	sb.WriteString("  );\n")
	sb.WriteString("}\n")
	return sb.String()
}

// mdxHeadJSX emits a <Head> block for the frontmatter title and description so
// markdown pages get a document <title> and meta description.
func mdxHeadJSX(fm map[string]any) string {
	title, _ := fm["title"].(string)
	desc, _ := fm["description"].(string)
	if title == "" && desc == "" {
		return ""
	}
	var sb strings.Builder
	sb.WriteString("      <Head>\n")
	if title != "" {
		sb.WriteString("        <title>{" + escape.JSStringDQ(title) + "}</title>\n")
	}
	if desc != "" {
		sb.WriteString("        <meta name=\"description\" content={" + escape.JSStringDQ(desc) + "} />\n")
	}
	sb.WriteString("      </Head>\n")
	return sb.String()
}

func escapeBundleTemplateLit(s string) string {
	s = strings.ReplaceAll(s, "`", "\\`")
	s = strings.ReplaceAll(s, "${", "\\${")
	return s
}

// rewriteCSSModuleRefs replaces CSS module member expressions (styles.card)
// with their hashed literal values across every bundled module. Each module's
// import statement binds a local name (styles) to a *.module.css file whose
// class->hash mapping was collected during resolution; member reads on that
// local name are swapped for the resolved class name so the irtree builder and
// hydration codegen emit the real value instead of a reference to the undefined
// runtime import.
func (b *Bundler) rewriteCSSModuleRefs() {
	for _, mod := range b.order {
		if mod.Program == nil || !mod.Rewritable {
			continue
		}
		localVars := map[string]map[string]string{} // local import name -> class->hash
		for _, stmt := range mod.Program.Body {
			imp, ok := stmt.(*ast.ImportStmt)
			if !ok || imp.Default == "" {
				continue
			}
			src := strings.Trim(imp.Source, "\"'")
			if !strings.Contains(src, ".module.css") {
				continue
			}
			// Resolve like every other import (relative, tsconfig paths,
			// baseUrl) so the key matches the cssModules map.
			var resolved string
			if filepath.IsAbs(src) {
				resolved = filepath.Clean(src)
			} else if r := b.resolveImportForModule(mod.Path, src); r != "" {
				resolved = r
			} else if strings.HasPrefix(src, ".") {
				resolved = filepath.Join(filepath.Dir(mod.Path), src)
			} else {
				resolved = filepath.Join(b.root, src)
			}
			if !filepath.IsAbs(resolved) {
				resolved = filepath.Join(b.root, resolved)
			}
			resolved = filepath.Clean(resolved)
			if info, ok := b.cssModules[resolved]; ok {
				localVars[imp.Default] = info.Mappings
			}
		}
		if len(localVars) == 0 {
			continue
		}
		rewriteCSSModuleStmts(mod.Program.Body, localVars)
	}
}

func rewriteCSSModuleStmts(stmts []ast.Stmt, locals map[string]map[string]string) {
	for _, stmt := range stmts {
		rewriteCSSModuleStmt(stmt, locals)
	}
}

func rewriteCSSModuleStmt(stmt ast.Stmt, locals map[string]map[string]string) {
	if stmt == nil {
		return
	}
	switch s := stmt.(type) {
	case *ast.ReturnStmt:
		s.Value = rewriteCSSModuleExpr(s.Value, locals)
	case *ast.VarStmt:
		for _, decl := range s.Decls {
			if decl.Init != nil {
				decl.Init = rewriteCSSModuleExpr(decl.Init, locals)
			}
		}
	case *ast.ExprStmt:
		s.Expression = rewriteCSSModuleExpr(s.Expression, locals)
	case *ast.FnDecl:
		for _, p := range s.Params {
			if p.Default != nil {
				p.Default = rewriteCSSModuleExpr(p.Default, locals)
			}
		}
		rewriteCSSModuleStmts(s.Body, locals)
	case *ast.ExportStmt:
		if s.Declaration != nil {
			rewriteCSSModuleStmt(s.Declaration, locals)
		}
	case *ast.IfStmt:
		s.Test = rewriteCSSModuleExpr(s.Test, locals)
		rewriteCSSModuleStmts(s.Consequent, locals)
		rewriteCSSModuleStmts(s.Alternate, locals)
	case *ast.BlockStmt:
		rewriteCSSModuleStmts(s.Body, locals)
	case *ast.ForStmt:
		if s.Init != nil {
			rewriteCSSModuleStmt(s.Init, locals)
		}
		if s.Test != nil {
			s.Test = rewriteCSSModuleExpr(s.Test, locals)
		}
		if s.Update != nil {
			s.Update = rewriteCSSModuleExpr(s.Update, locals)
		}
		rewriteCSSModuleStmts(s.Body, locals)
	case *ast.ForInStmt:
		if s.Left != nil {
			s.Left = rewriteCSSModuleExpr(s.Left, locals)
		}
		if s.Right != nil {
			s.Right = rewriteCSSModuleExpr(s.Right, locals)
		}
		rewriteCSSModuleStmts(s.Body, locals)
	case *ast.SwitchStmt:
		s.Discriminant = rewriteCSSModuleExpr(s.Discriminant, locals)
		for _, c := range s.Cases {
			if c.Test != nil {
				c.Test = rewriteCSSModuleExpr(c.Test, locals)
			}
			rewriteCSSModuleStmts(c.Body, locals)
		}
	case *ast.TryStmt:
		rewriteCSSModuleStmts(s.Body, locals)
		if s.Catch != nil {
			rewriteCSSModuleStmts(s.Catch.Body, locals)
		}
		rewriteCSSModuleStmts(s.Finally, locals)
	case *ast.ThrowStmt:
		s.Value = rewriteCSSModuleExpr(s.Value, locals)
	case *ast.WhileStmt:
		s.Test = rewriteCSSModuleExpr(s.Test, locals)
		rewriteCSSModuleStmts(s.Body, locals)
	case *ast.DoWhileStmt:
		s.Test = rewriteCSSModuleExpr(s.Test, locals)
		rewriteCSSModuleStmts(s.Body, locals)
	}
}

func rewriteCSSModuleExpr(expr ast.Expr, locals map[string]map[string]string) ast.Expr {
	if expr == nil {
		return nil
	}
	switch e := expr.(type) {
	case *ast.MemberExpr:
		if id, ok := e.Object.(*ast.Identifier); ok {
			if mappings, ok := locals[id.Name]; ok {
				if key, ok := cssModuleMemberKey(e); ok {
					if hash, ok := mappings[key]; ok {
						return &ast.Literal{Kind: ast.StringLit, Value: hash}
					}
				}
			}
		}
		e.Object = rewriteCSSModuleExpr(e.Object, locals)
		if e.Computed {
			e.Property = rewriteCSSModuleExpr(e.Property, locals)
		}
	case *ast.CallExpr:
		e.Callee = rewriteCSSModuleExpr(e.Callee, locals)
		for i, arg := range e.Args {
			e.Args[i] = rewriteCSSModuleExpr(arg, locals)
		}
	case *ast.ObjectExpr:
		for _, prop := range e.Properties {
			prop.Value = rewriteCSSModuleExpr(prop.Value, locals)
		}
	case *ast.ArrayExpr:
		for i, elem := range e.Elements {
			e.Elements[i] = rewriteCSSModuleExpr(elem, locals)
		}
	case *ast.BinaryExpr:
		e.Left = rewriteCSSModuleExpr(e.Left, locals)
		e.Right = rewriteCSSModuleExpr(e.Right, locals)
	case *ast.UnaryExpr:
		e.Arg = rewriteCSSModuleExpr(e.Arg, locals)
	case *ast.ConditionalExpr:
		e.Test = rewriteCSSModuleExpr(e.Test, locals)
		e.Consequent = rewriteCSSModuleExpr(e.Consequent, locals)
		e.Alternate = rewriteCSSModuleExpr(e.Alternate, locals)
	case *ast.TypeAssertion:
		e.Expr = rewriteCSSModuleExpr(e.Expr, locals)
	case *ast.ArrowFn:
		for _, p := range e.Params {
			if p.Default != nil {
				p.Default = rewriteCSSModuleExpr(p.Default, locals)
			}
		}
		rewriteCSSModuleStmts(e.Body, locals)
	case *ast.TemplateExpr:
		for i, part := range e.Parts {
			e.Parts[i] = rewriteCSSModuleExpr(part, locals)
		}
	case *ast.NewExpr:
		e.Callee = rewriteCSSModuleExpr(e.Callee, locals)
		for i, arg := range e.Args {
			e.Args[i] = rewriteCSSModuleExpr(arg, locals)
		}
	case *ast.AwaitExpr:
		e.Arg = rewriteCSSModuleExpr(e.Arg, locals)
	case *ast.DynamicImport:
		e.Arg = rewriteCSSModuleExpr(e.Arg, locals)
	case *ast.ImportMetaExpr:
	case *ast.JSXElement:
		if e.Opening != nil {
			for _, attr := range e.Opening.Attributes {
				if attr.Value != nil {
					attr.Value = rewriteCSSModuleExpr(attr.Value, locals)
				}
			}
		}
		for i, child := range e.Children {
			e.Children[i] = rewriteCSSModuleJSXChild(child, locals)
		}
	case *ast.JSXFragment:
		for i, child := range e.Children {
			e.Children[i] = rewriteCSSModuleJSXChild(child, locals)
		}
	}
	return expr
}

// cssModuleMemberKey returns the class key read by `styles.key` or
// `styles["key"]`.
func cssModuleMemberKey(e *ast.MemberExpr) (string, bool) {
	if !e.Computed {
		if prop, ok := e.Property.(*ast.Identifier); ok {
			return prop.Name, true
		}
		return "", false
	}
	if lit, ok := e.Property.(*ast.Literal); ok && lit.Kind == ast.StringLit {
		return lit.Value, true
	}
	return "", false
}

func rewriteCSSModuleJSXChild(child ast.JSXChild, locals map[string]map[string]string) ast.JSXChild {
	switch c := child.(type) {
	case *ast.JSXExprContainer:
		c.Expression = rewriteCSSModuleExpr(c.Expression, locals)
		return c
	case *ast.JSXElementChild:
		c.Element = rewriteCSSModuleExpr(c.Element, locals).(*ast.JSXElement)
		return c
	case *ast.JSXFragmentChild:
		c.Fragment = rewriteCSSModuleExpr(c.Fragment, locals).(*ast.JSXFragment)
		return c
	}
	return child
}

// rewriteAssetImportRefs replaces imported-asset binding reads with their
// hashed site URL literal across every bundled module. Each module's
// `import logo from './logo.png'` binds a local name (logo) to an asset file;
// bare reads of that local name are swapped for the resolved /assets/... URL so
// the irtree builder and hydration codegen emit the real URL instead of a
// reference to a runtime import that never exists.
func (b *Bundler) rewriteAssetImportRefs() {
	byPath := make(map[string]*Module, len(b.order))
	for _, mod := range b.order {
		if mod != nil && mod.Program != nil {
			byPath[filepath.Clean(mod.Path)] = mod
		}
	}
	r := newAssetResolver(b, byPath)
	for _, mod := range b.order {
		if mod.Program == nil {
			continue
		}
		// locals and spaces hold every binding that stands for an asset URL,
		// found through re-exports as well; directSpaces only the namespaces
		// imported straight from an asset file.
		locals, spaces, directSpaces := r.bindings(mod)
		if len(locals) == 0 && len(spaces) == 0 {
			continue
		}
		if !mod.Rewritable {
			// The module imports no asset itself, so its AST may be shared
			// through the parse cache: rewrite a private copy.
			mod.Program = cloneProgram(mod.Program)
			mod.Rewritable = true
		}
		rewriteAssetRefsStmts(mod.Program.Body, locals)
		rewriteAssetNamespaceRefs(mod.Program.Body, spaces)
		b.reportUnresolvedAssetRefs(mod, locals, directSpaces)
	}
}

// importedAssetURL returns the hashed URL of the asset an import statement
// loads, when its source is a bundled asset file.
func (b *Bundler) importedAssetURL(importer string, imp *ast.ImportStmt) (string, bool) {
	return b.assetURLForSource(importer, imp.Source)
}

// assetURLForSource is importedAssetURL for a bare import or re-export source.
func (b *Bundler) assetURLForSource(importer, source string) (string, bool) {
	if source == "" {
		return "", false
	}
	src := strings.Trim(source, "\"'")
	// Resolve the way the import itself was resolved, so a tsconfig alias
	// (`@/assets/logo.png`) finds the same file as a relative path.
	resolved := b.resolveImportForModule(importer, src)
	if resolved == "" {
		resolved = src
		if !filepath.IsAbs(resolved) {
			resolved = filepath.Join(b.root, resolved)
		}
		if strings.HasPrefix(src, ".") {
			resolved = filepath.Join(filepath.Dir(importer), src)
			if !filepath.IsAbs(resolved) {
				resolved = filepath.Join(b.root, resolved)
			}
		}
	}
	url, ok := b.assets[filepath.Clean(resolved)]
	return sitepath.Join(b.urlBase, url), ok
}

func rewriteAssetRefsStmts(stmts []ast.Stmt, locals map[string]string) {
	for _, stmt := range stmts {
		rewriteAssetRefsStmt(stmt, locals)
	}
}

func rewriteAssetRefsStmt(stmt ast.Stmt, locals map[string]string) {
	if stmt == nil {
		return
	}
	switch s := stmt.(type) {
	case *ast.ReturnStmt:
		s.Value = rewriteAssetRefsExpr(s.Value, locals)
	case *ast.VarStmt:
		for _, decl := range s.Decls {
			if decl.Init != nil {
				decl.Init = rewriteAssetRefsExpr(decl.Init, locals)
			}
		}
	case *ast.ExprStmt:
		s.Expression = rewriteAssetRefsExpr(s.Expression, locals)
	case *ast.FnDecl:
		for _, p := range s.Params {
			if p.Default != nil {
				p.Default = rewriteAssetRefsExpr(p.Default, locals)
			}
		}
		rewriteAssetRefsStmts(s.Body, locals)
	case *ast.ExportStmt:
		if s.Declaration != nil {
			rewriteAssetRefsStmt(s.Declaration, locals)
		}
	case *ast.IfStmt:
		s.Test = rewriteAssetRefsExpr(s.Test, locals)
		rewriteAssetRefsStmts(s.Consequent, locals)
		rewriteAssetRefsStmts(s.Alternate, locals)
	case *ast.ForStmt:
		if s.Init != nil {
			rewriteAssetRefsStmt(s.Init, locals)
		}
		s.Test = rewriteAssetRefsExpr(s.Test, locals)
		s.Update = rewriteAssetRefsExpr(s.Update, locals)
		rewriteAssetRefsStmts(s.Body, locals)
	case *ast.WhileStmt:
		s.Test = rewriteAssetRefsExpr(s.Test, locals)
		rewriteAssetRefsStmts(s.Body, locals)
	case *ast.DoWhileStmt:
		s.Test = rewriteAssetRefsExpr(s.Test, locals)
		rewriteAssetRefsStmts(s.Body, locals)
	case *ast.SwitchStmt:
		s.Discriminant = rewriteAssetRefsExpr(s.Discriminant, locals)
		for _, c := range s.Cases {
			c.Test = rewriteAssetRefsExpr(c.Test, locals)
			rewriteAssetRefsStmts(c.Body, locals)
		}
	case *ast.TryStmt:
		rewriteAssetRefsStmts(s.Body, locals)
		if s.Catch != nil {
			rewriteAssetRefsStmts(s.Catch.Body, locals)
		}
		rewriteAssetRefsStmts(s.Finally, locals)
	case *ast.ForInStmt:
		s.Right = rewriteAssetRefsExpr(s.Right, locals)
		rewriteAssetRefsStmts(s.Body, locals)
	case *ast.BlockStmt:
		rewriteAssetRefsStmts(s.Body, locals)
	case *ast.LabeledStmt:
		rewriteAssetRefsStmt(s.Body, locals)
	case *ast.ThrowStmt:
		s.Value = rewriteAssetRefsExpr(s.Value, locals)
	case *ast.ClassDecl:
		rewriteAssetRefsClass(s, locals)
	}
}

func rewriteAssetRefsClass(c *ast.ClassDecl, locals map[string]string) {
	if c == nil {
		return
	}
	c.SuperClass = rewriteAssetRefsExpr(c.SuperClass, locals)
	for _, m := range c.Members {
		if m == nil {
			continue
		}
		if m.Init != nil {
			m.Init = rewriteAssetRefsExpr(m.Init, locals)
		}
		for _, p := range m.Params {
			if p != nil && p.Default != nil {
				p.Default = rewriteAssetRefsExpr(p.Default, locals)
			}
		}
		rewriteAssetRefsStmts(m.Body, locals)
	}
}

// rewriteAssetRefsExpr replaces bare Identifier reads that shadow-resolve to an
// asset import binding with the bound URL string literal.
func rewriteAssetRefsExpr(expr ast.Expr, locals map[string]string) ast.Expr {
	if expr == nil {
		return nil
	}
	switch e := expr.(type) {
	case *ast.Identifier:
		if url, ok := locals[e.Name]; ok && e.Name != "undefined" {
			return &ast.Literal{Kind: ast.StringLit, Value: url}
		}
		return e
	case *ast.MemberExpr:
		e.Object = rewriteAssetRefsExpr(e.Object, locals)
		if e.Computed {
			e.Property = rewriteAssetRefsExpr(e.Property, locals)
		}
		return e
	case *ast.CallExpr:
		e.Callee = rewriteAssetRefsExpr(e.Callee, locals)
		for i, arg := range e.Args {
			e.Args[i] = rewriteAssetRefsExpr(arg, locals)
		}
		return e
	case *ast.NewExpr:
		e.Callee = rewriteAssetRefsExpr(e.Callee, locals)
		for i, arg := range e.Args {
			e.Args[i] = rewriteAssetRefsExpr(arg, locals)
		}
		return e
	case *ast.AwaitExpr:
		e.Arg = rewriteAssetRefsExpr(e.Arg, locals)
		return e
	case *ast.DynamicImport:
		e.Arg = rewriteAssetRefsExpr(e.Arg, locals)
		return e
	case *ast.ImportMetaExpr:
		return e
	case *ast.UnaryExpr:
		e.Arg = rewriteAssetRefsExpr(e.Arg, locals)
		return e
	case *ast.BinaryExpr:
		e.Left = rewriteAssetRefsExpr(e.Left, locals)
		e.Right = rewriteAssetRefsExpr(e.Right, locals)
		return e
	case *ast.ConditionalExpr:
		e.Test = rewriteAssetRefsExpr(e.Test, locals)
		e.Consequent = rewriteAssetRefsExpr(e.Consequent, locals)
		e.Alternate = rewriteAssetRefsExpr(e.Alternate, locals)
		return e
	case *ast.TypeAssertion:
		e.Expr = rewriteAssetRefsExpr(e.Expr, locals)
		return e
	case *ast.ThisExpr:
		return e
	case *ast.ArrowFn:
		for i, p := range e.Params {
			if p.Default != nil {
				e.Params[i].Default = rewriteAssetRefsExpr(p.Default, locals)
			}
		}
		rewriteAssetRefsStmts(e.Body, locals)
		return e
	case *ast.ArrayExpr:
		for i, el := range e.Elements {
			e.Elements[i] = rewriteAssetRefsExpr(el, locals)
		}
		return e
	case *ast.ObjectExpr:
		for _, prop := range e.Properties {
			if prop.Value != nil {
				prop.Value = rewriteAssetRefsExpr(prop.Value, locals)
			}
		}
		return e
	case *ast.TemplateExpr:
		for i, p := range e.Parts {
			e.Parts[i] = rewriteAssetRefsExpr(p, locals)
		}
		return e
	case *ast.TaggedTemplateExpr:
		e.Tag = rewriteAssetRefsExpr(e.Tag, locals)
		if q, ok := rewriteAssetRefsExpr(e.Quasi, locals).(*ast.TemplateExpr); ok {
			e.Quasi = q
		}
		return e
	case *ast.ParenExpr:
		e.Expr = rewriteAssetRefsExpr(e.Expr, locals)
		return e
	case *ast.ClassExpr:
		rewriteAssetRefsClass(e.Class, locals)
		return e
	case *ast.JSXElement:
		if e.Opening != nil {
			for _, attr := range e.Opening.Attributes {
				if attr.Value != nil {
					attr.Value = rewriteAssetRefsExpr(attr.Value, locals)
				}
			}
		}
		for i, child := range e.Children {
			e.Children[i] = rewriteAssetJSXChild(child, locals)
		}
		return e
	case *ast.JSXFragment:
		for i, child := range e.Children {
			e.Children[i] = rewriteAssetJSXChild(child, locals)
		}
		return e
	}
	return expr
}

func rewriteAssetJSXChild(child ast.JSXChild, locals map[string]string) ast.JSXChild {
	switch c := child.(type) {
	case *ast.JSXExprContainer:
		c.Expression = rewriteAssetRefsExpr(c.Expression, locals)
		return c
	case *ast.JSXElementChild:
		c.Element = rewriteAssetRefsExpr(c.Element, locals).(*ast.JSXElement)
		return c
	case *ast.JSXFragmentChild:
		c.Fragment = rewriteAssetRefsExpr(c.Fragment, locals).(*ast.JSXFragment)
		return c
	}
	return child
}

// workerSourceExts are the source extensions a `new Worker(...)` target may
// have. Anything else in a Worker call is left untouched.
var workerSourceExts = map[string]bool{".ts": true, ".tsx": true, ".js": true, ".jsx": true}

// rewriteWorkerRefs scans every bundled module for `new Worker(...)` /
// `Worker(...)` calls whose first argument is a string literal or
// `new URL(<literal>, import.meta.url)`. The referenced source file is
// registered as a worker (emitted at /workers/<name>-<hash>.js) and the
// argument is rewritten to its URL so both the hydration JS and the browser
// load the bundled worker instead of a stray source file.
func (b *Bundler) rewriteWorkerRefs() {
	for _, mod := range b.order {
		if mod.Program == nil || !mod.Rewritable {
			continue
		}
		for _, stmt := range mod.Program.Body {
			rewriteWorkerStmt(stmt, b, mod.Path)
		}
	}
}

func rewriteWorkerStmt(stmt ast.Stmt, b *Bundler, importer string) {
	if stmt == nil {
		return
	}
	switch s := stmt.(type) {
	case *ast.ReturnStmt:
		s.Value = rewriteWorkerExpr(s.Value, b, importer)
	case *ast.VarStmt:
		for _, decl := range s.Decls {
			if decl.Init != nil {
				decl.Init = rewriteWorkerExpr(decl.Init, b, importer)
			}
		}
	case *ast.ExprStmt:
		s.Expression = rewriteWorkerExpr(s.Expression, b, importer)
	case *ast.FnDecl:
		for _, p := range s.Params {
			if p.Default != nil {
				p.Default = rewriteWorkerExpr(p.Default, b, importer)
			}
		}
		for _, body := range s.Body {
			rewriteWorkerStmt(body, b, importer)
		}
	case *ast.ExportStmt:
		if s.Declaration != nil {
			rewriteWorkerStmt(s.Declaration, b, importer)
		}
	case *ast.IfStmt:
		s.Test = rewriteWorkerExpr(s.Test, b, importer)
		rewriteWorkerStmts(s.Consequent, b, importer)
		rewriteWorkerStmts(s.Alternate, b, importer)
	case *ast.ForStmt:
		if s.Init != nil {
			rewriteWorkerStmt(s.Init, b, importer)
		}
		s.Test = rewriteWorkerExpr(s.Test, b, importer)
		s.Update = rewriteWorkerExpr(s.Update, b, importer)
		rewriteWorkerStmts(s.Body, b, importer)
	case *ast.WhileStmt:
		s.Test = rewriteWorkerExpr(s.Test, b, importer)
		rewriteWorkerStmts(s.Body, b, importer)
	case *ast.DoWhileStmt:
		s.Test = rewriteWorkerExpr(s.Test, b, importer)
		rewriteWorkerStmts(s.Body, b, importer)
	case *ast.SwitchStmt:
		s.Discriminant = rewriteWorkerExpr(s.Discriminant, b, importer)
		for _, c := range s.Cases {
			c.Test = rewriteWorkerExpr(c.Test, b, importer)
			rewriteWorkerStmts(c.Body, b, importer)
		}
	case *ast.TryStmt:
		rewriteWorkerStmts(s.Body, b, importer)
		if s.Catch != nil {
			rewriteWorkerStmts(s.Catch.Body, b, importer)
		}
		rewriteWorkerStmts(s.Finally, b, importer)
	}
}

func rewriteWorkerStmts(stmts []ast.Stmt, b *Bundler, importer string) {
	for _, stmt := range stmts {
		rewriteWorkerStmt(stmt, b, importer)
	}
}

// rewriteWorkerExpr walks an expression, rewriting Worker constructor calls.
// It recurses through every expression position so `new Worker(...)` can appear
// anywhere (assignment, arrow body, prop value, JSX attr, etc.).
func rewriteWorkerExpr(expr ast.Expr, b *Bundler, importer string) ast.Expr {
	if expr == nil {
		return nil
	}
	switch e := expr.(type) {
	case *ast.NewExpr:
		if isWorkerCallee(e.Callee) {
			rewriteWorkerCallee(&e.Args, e.Args, b, importer)
			return e
		}
		e.Callee = rewriteWorkerExpr(e.Callee, b, importer)
		for i, arg := range e.Args {
			e.Args[i] = rewriteWorkerExpr(arg, b, importer)
		}
		return e
	case *ast.CallExpr:
		if isWorkerCallee(e.Callee) {
			rewriteWorkerCallee(&e.Args, e.Args, b, importer)
			return e
		}
		e.Callee = rewriteWorkerExpr(e.Callee, b, importer)
		for i, arg := range e.Args {
			e.Args[i] = rewriteWorkerExpr(arg, b, importer)
		}
		return e
	case *ast.Identifier:
		return e
	case *ast.MemberExpr:
		e.Object = rewriteWorkerExpr(e.Object, b, importer)
		if e.Computed {
			e.Property = rewriteWorkerExpr(e.Property, b, importer)
		}
		return e
	case *ast.AwaitExpr:
		e.Arg = rewriteWorkerExpr(e.Arg, b, importer)
		return e
	case *ast.DynamicImport:
		e.Arg = rewriteWorkerExpr(e.Arg, b, importer)
		return e
	case *ast.ImportMetaExpr:
		return e
	case *ast.UnaryExpr:
		e.Arg = rewriteWorkerExpr(e.Arg, b, importer)
		return e
	case *ast.BinaryExpr:
		e.Left = rewriteWorkerExpr(e.Left, b, importer)
		e.Right = rewriteWorkerExpr(e.Right, b, importer)
		return e
	case *ast.ConditionalExpr:
		e.Test = rewriteWorkerExpr(e.Test, b, importer)
		e.Consequent = rewriteWorkerExpr(e.Consequent, b, importer)
		e.Alternate = rewriteWorkerExpr(e.Alternate, b, importer)
		return e
	case *ast.TypeAssertion:
		e.Expr = rewriteWorkerExpr(e.Expr, b, importer)
		return e
	case *ast.ThisExpr:
		return e
	case *ast.ArrowFn:
		for i, p := range e.Params {
			if p.Default != nil {
				e.Params[i].Default = rewriteWorkerExpr(p.Default, b, importer)
			}
		}
		rewriteWorkerStmts(e.Body, b, importer)
		return e
	case *ast.ArrayExpr:
		for i, el := range e.Elements {
			e.Elements[i] = rewriteWorkerExpr(el, b, importer)
		}
		return e
	case *ast.ObjectExpr:
		for _, prop := range e.Properties {
			if prop.Value != nil {
				prop.Value = rewriteWorkerExpr(prop.Value, b, importer)
			}
		}
		return e
	case *ast.TemplateExpr:
		for i, p := range e.Parts {
			e.Parts[i] = rewriteWorkerExpr(p, b, importer)
		}
		return e
	case *ast.JSXElement:
		if e.Opening != nil {
			for _, attr := range e.Opening.Attributes {
				if attr.Value != nil {
					attr.Value = rewriteWorkerExpr(attr.Value, b, importer)
				}
			}
		}
		for i, child := range e.Children {
			e.Children[i] = rewriteWorkerJSXChild(child, b, importer)
		}
		return e
	case *ast.JSXFragment:
		for i, child := range e.Children {
			e.Children[i] = rewriteWorkerJSXChild(child, b, importer)
		}
		return e
	}
	return expr
}

func rewriteWorkerJSXChild(child ast.JSXChild, b *Bundler, importer string) ast.JSXChild {
	switch c := child.(type) {
	case *ast.JSXExprContainer:
		c.Expression = rewriteWorkerExpr(c.Expression, b, importer)
		return c
	case *ast.JSXElementChild:
		c.Element = rewriteWorkerExpr(c.Element, b, importer).(*ast.JSXElement)
		return c
	case *ast.JSXFragmentChild:
		c.Fragment = rewriteWorkerExpr(c.Fragment, b, importer).(*ast.JSXFragment)
		return c
	}
	return child
}

func isWorkerCallee(callee ast.Expr) bool {
	switch c := callee.(type) {
	case *ast.Identifier:
		return c.Name == "Worker"
	case *ast.MemberExpr:
		if c.Computed {
			return false
		}
		if prop, ok := c.Property.(*ast.Identifier); ok && prop.Name == "Worker" {
			if obj, ok := c.Object.(*ast.Identifier); ok {
				return obj.Name == "window" || obj.Name == "self" || obj.Name == "globalThis"
			}
		}
	}
	return false
}

// rewriteWorkerCallee resolves the first Worker argument to a registered worker
// URL and replaces the argument with it.
func rewriteWorkerCallee(args *[]ast.Expr, original []ast.Expr, b *Bundler, importer string) {
	if len(original) == 0 {
		return
	}
	candidate := ""
	switch arg := original[0].(type) {
	case *ast.Literal:
		if arg.Kind == ast.StringLit {
			candidate = arg.Value
		}
	case *ast.NewExpr:
		if urlCallee, ok := arg.Callee.(*ast.Identifier); ok && urlCallee.Name == "URL" && len(arg.Args) > 0 {
			if lit, ok := arg.Args[0].(*ast.Literal); ok && lit.Kind == ast.StringLit {
				candidate = lit.Value
			}
		}
	}
	if candidate == "" {
		return
	}
	abs := resolveWorkerPath(importer, candidate, b.root)
	if abs == "" {
		return
	}
	ext := strings.ToLower(filepath.Ext(abs))
	if !workerSourceExts[ext] {
		return
	}
	url, ok := b.workers[abs]
	if !ok {
		data, err := os.ReadFile(abs)
		if err != nil {
			return
		}
		base := filepath.Base(abs)
		name := strings.TrimSuffix(base, ext)
		url = "/workers/" + name + "-" + hashBytes(data) + ".js"
		b.workers[abs] = url
	}
	if workerOptionsModuleStyle(original) {
		b.workerEsm[abs] = true
	}
	(*args)[0] = &ast.Literal{Kind: ast.StringLit, Value: sitepath.Join(b.urlBase, url)}
}

// workerOptionsModuleStyle reports whether the Worker options object opts into
// `{ type: 'module' }` (an ES-module worker).
func workerOptionsModuleStyle(args []ast.Expr) bool {
	if len(args) < 2 {
		return false
	}
	obj, ok := args[1].(*ast.ObjectExpr)
	if !ok {
		return false
	}
	for _, prop := range obj.Properties {
		if prop.Spread || prop.Shorthand {
			continue
		}
		if prop.Key != "type" {
			continue
		}
		if lit, ok := prop.Value.(*ast.Literal); ok && lit.Kind == ast.StringLit && lit.Value == "module" {
			return true
		}
	}
	return false
}

// resolveWorkerPath resolves a Worker argument target to an absolute source
// path, appending common source extensions when the literal has none.
func resolveWorkerPath(importer, candidate, root string) string {
	abs := candidate
	if !filepath.IsAbs(abs) {
		abs = filepath.Join(filepath.Dir(importer), abs)
		if !filepath.IsAbs(abs) {
			abs = filepath.Join(root, abs)
		}
	}
	abs = filepath.Clean(abs)
	if fileExists(abs) {
		return abs
	}
	for _, ext := range []string{".ts", ".tsx", ".js", ".jsx"} {
		if fileExists(abs + ext) {
			return abs + ext
		}
	}
	return ""
}

// dynamicImportSourceExts are the source extensions a dynamic `import()`
// target may have. Anything else (css, assets, json) is left
// untouched so we never rewrite an import to a chunk we can't build.
var dynamicImportSourceExts = map[string]bool{".ts": true, ".tsx": true, ".js": true, ".jsx": true, ".mjs": true, ".cjs": true}

// rewriteDynamicImportRefs scans every bundled module for a dynamic
// `import('<spec>')` whose specifier resolves to a real source file. The target
// is registered as a chunk (emitted at /chunks/<name>-<hash>.js) and the import
// argument is rewritten to that URL, so the built site fetches a bundled module
// instead of a stray source file (which would 404 or be unreachable).
func (b *Bundler) rewriteDynamicImportRefs() {
	for _, mod := range b.order {
		if mod.Program == nil || !mod.Rewritable {
			continue
		}
		for _, stmt := range mod.Program.Body {
			rewriteDynamicImportStmt(stmt, b, mod.Path)
		}
	}
}

func rewriteDynamicImportStmt(stmt ast.Stmt, b *Bundler, importer string) {
	if stmt == nil {
		return
	}
	switch s := stmt.(type) {
	case *ast.ReturnStmt:
		s.Value = rewriteDynamicImportExpr(s.Value, b, importer)
	case *ast.VarStmt:
		for _, decl := range s.Decls {
			if decl.Init != nil {
				decl.Init = rewriteDynamicImportExpr(decl.Init, b, importer)
			}
		}
	case *ast.ExprStmt:
		s.Expression = rewriteDynamicImportExpr(s.Expression, b, importer)
	case *ast.FnDecl:
		for _, p := range s.Params {
			if p.Default != nil {
				p.Default = rewriteDynamicImportExpr(p.Default, b, importer)
			}
		}
		for _, body := range s.Body {
			rewriteDynamicImportStmt(body, b, importer)
		}
	case *ast.ExportStmt:
		if s.Declaration != nil {
			rewriteDynamicImportStmt(s.Declaration, b, importer)
		}
	case *ast.IfStmt:
		s.Test = rewriteDynamicImportExpr(s.Test, b, importer)
		rewriteDynamicImportStmts(s.Consequent, b, importer)
		rewriteDynamicImportStmts(s.Alternate, b, importer)
	case *ast.BlockStmt:
		rewriteDynamicImportStmts(s.Body, b, importer)
	case *ast.ForStmt:
		if s.Init != nil {
			rewriteDynamicImportStmt(s.Init, b, importer)
		}
		s.Test = rewriteDynamicImportExpr(s.Test, b, importer)
		s.Update = rewriteDynamicImportExpr(s.Update, b, importer)
		rewriteDynamicImportStmts(s.Body, b, importer)
	case *ast.WhileStmt:
		s.Test = rewriteDynamicImportExpr(s.Test, b, importer)
		rewriteDynamicImportStmts(s.Body, b, importer)
	case *ast.DoWhileStmt:
		s.Test = rewriteDynamicImportExpr(s.Test, b, importer)
		rewriteDynamicImportStmts(s.Body, b, importer)
	case *ast.SwitchStmt:
		s.Discriminant = rewriteDynamicImportExpr(s.Discriminant, b, importer)
		for _, c := range s.Cases {
			c.Test = rewriteDynamicImportExpr(c.Test, b, importer)
			rewriteDynamicImportStmts(c.Body, b, importer)
		}
	case *ast.TryStmt:
		rewriteDynamicImportStmts(s.Body, b, importer)
		if s.Catch != nil {
			rewriteDynamicImportStmts(s.Catch.Body, b, importer)
		}
		rewriteDynamicImportStmts(s.Finally, b, importer)
	case *ast.ThrowStmt:
		s.Value = rewriteDynamicImportExpr(s.Value, b, importer)
	}
}

func rewriteDynamicImportStmts(stmts []ast.Stmt, b *Bundler, importer string) {
	for _, stmt := range stmts {
		rewriteDynamicImportStmt(stmt, b, importer)
	}
}

// rewriteDynamicImportExpr walks an expression, rewriting `import(<literal>)`
// arguments. It recurses through every expression position so a dynamic import
// can appear anywhere (effect bodies, event handlers, JSX expr containers, ...).
func rewriteDynamicImportExpr(expr ast.Expr, b *Bundler, importer string) ast.Expr {
	if expr == nil {
		return nil
	}
	switch e := expr.(type) {
	case *ast.DynamicImport:
		rewriteDynamicImportCallee(&e.Arg, b, importer)
		return e
	case *ast.Identifier:
		return e
	case *ast.MemberExpr:
		e.Object = rewriteDynamicImportExpr(e.Object, b, importer)
		if e.Computed {
			e.Property = rewriteDynamicImportExpr(e.Property, b, importer)
		}
		return e
	case *ast.CallExpr:
		e.Callee = rewriteDynamicImportExpr(e.Callee, b, importer)
		for i, arg := range e.Args {
			e.Args[i] = rewriteDynamicImportExpr(arg, b, importer)
		}
		return e
	case *ast.NewExpr:
		e.Callee = rewriteDynamicImportExpr(e.Callee, b, importer)
		for i, arg := range e.Args {
			e.Args[i] = rewriteDynamicImportExpr(arg, b, importer)
		}
		return e
	case *ast.AwaitExpr:
		e.Arg = rewriteDynamicImportExpr(e.Arg, b, importer)
		return e
	case *ast.UnaryExpr:
		e.Arg = rewriteDynamicImportExpr(e.Arg, b, importer)
		return e
	case *ast.BinaryExpr:
		e.Left = rewriteDynamicImportExpr(e.Left, b, importer)
		e.Right = rewriteDynamicImportExpr(e.Right, b, importer)
		return e
	case *ast.ConditionalExpr:
		e.Test = rewriteDynamicImportExpr(e.Test, b, importer)
		e.Consequent = rewriteDynamicImportExpr(e.Consequent, b, importer)
		e.Alternate = rewriteDynamicImportExpr(e.Alternate, b, importer)
		return e
	case *ast.TypeAssertion:
		e.Expr = rewriteDynamicImportExpr(e.Expr, b, importer)
		return e
	case *ast.ThisExpr:
		return e
	case *ast.ArrowFn:
		for i, p := range e.Params {
			if p.Default != nil {
				e.Params[i].Default = rewriteDynamicImportExpr(p.Default, b, importer)
			}
		}
		rewriteDynamicImportStmts(e.Body, b, importer)
		return e
	case *ast.ArrayExpr:
		for i, el := range e.Elements {
			e.Elements[i] = rewriteDynamicImportExpr(el, b, importer)
		}
		return e
	case *ast.ObjectExpr:
		for _, prop := range e.Properties {
			if prop.Value != nil {
				prop.Value = rewriteDynamicImportExpr(prop.Value, b, importer)
			}
		}
		return e
	case *ast.TemplateExpr:
		for i, p := range e.Parts {
			e.Parts[i] = rewriteDynamicImportExpr(p, b, importer)
		}
		return e
	case *ast.JSXElement:
		if e.Opening != nil {
			for _, attr := range e.Opening.Attributes {
				if attr.Value != nil {
					attr.Value = rewriteDynamicImportExpr(attr.Value, b, importer)
				}
			}
		}
		for i, child := range e.Children {
			e.Children[i] = rewriteDynamicImportJSXChild(child, b, importer)
		}
		return e
	case *ast.JSXFragment:
		for i, child := range e.Children {
			e.Children[i] = rewriteDynamicImportJSXChild(child, b, importer)
		}
		return e
	}
	return expr
}

func rewriteDynamicImportJSXChild(child ast.JSXChild, b *Bundler, importer string) ast.JSXChild {
	switch c := child.(type) {
	case *ast.JSXExprContainer:
		c.Expression = rewriteDynamicImportExpr(c.Expression, b, importer)
		return c
	case *ast.JSXElementChild:
		c.Element = rewriteDynamicImportExpr(c.Element, b, importer).(*ast.JSXElement)
		return c
	case *ast.JSXFragmentChild:
		c.Fragment = rewriteDynamicImportExpr(c.Fragment, b, importer).(*ast.JSXFragment)
		return c
	}
	return child
}

// dynamicChunkFormat names the compilation of import() chunks: 2 since
// modules with JSX or runtime imports are compiled like page code.
const dynamicChunkFormat = "krate-chunk-2\n"

// rewriteDynamicImportCallee resolves a dynamic import target to a registered
// chunk URL and replaces the argument with the URL literal.
func rewriteDynamicImportCallee(arg *ast.Expr, b *Bundler, importer string) {
	if arg == nil || *arg == nil {
		return
	}
	candidate := ""
	switch a := (*arg).(type) {
	case *ast.Literal:
		if a.Kind == ast.StringLit {
			candidate = a.Value
		}
	case *ast.TemplateExpr:
		if len(a.Parts) == 1 {
			if lit, ok := a.Parts[0].(*ast.Literal); ok && lit.Kind == ast.StringLit {
				candidate = lit.Value
			}
		}
	}
	if candidate == "" {
		return
	}
	var abs string
	if isBareSpecifier(candidate) || strings.HasPrefix(candidate, "#") {
		// Use the same aliases and browser export conditions as static imports.
		abs = b.Resolve(importer, candidate)
	} else {
		abs = resolveDynamicImportPath(importer, candidate, b.root)
	}
	if abs == "" {
		return
	}
	ext := strings.ToLower(filepath.Ext(abs))
	if !dynamicImportSourceExts[ext] {
		return
	}
	base := filepath.Base(abs)
	name := strings.TrimSuffix(base, filepath.Ext(base))
	data, err := os.ReadFile(abs)
	if err != nil {
		return
	}
	// The salt gives chunks a new URL whenever the way they are compiled
	// changes, so a cached copy from an older build is never reused.
	url := "/chunks/" + name + "-" + hashBytes(append([]byte(dynamicChunkFormat), data...)) + ".js"
	if existing, ok := b.dynImports[abs]; ok {
		url = existing
	} else {
		b.dynImports[abs] = url
	}
	if !slices.Contains(b.dynSites[abs], importer) {
		b.dynSites[abs] = append(b.dynSites[abs], importer)
	}
	// Keep the argument literal for single-expression imports so
	// `import(...)` still reads as a module specifier; a plain string literal
	// is what we produce for worker/asset rewrites as well.
	*arg = &ast.Literal{Kind: ast.StringLit, Value: sitepath.Join(b.urlBase, url)}
}

// resolveDynamicImportPath resolves a dynamic import specifier to an absolute
// source path, appending common source extensions when the literal has none.
func resolveDynamicImportPath(importer, candidate, root string) string {
	abs := candidate
	if !filepath.IsAbs(abs) {
		abs = filepath.Join(filepath.Dir(importer), abs)
		if !filepath.IsAbs(abs) {
			abs = filepath.Join(root, abs)
		}
	}
	abs = filepath.Clean(abs)
	if fileExists(abs) {
		return abs
	}
	for _, ext := range []string{".ts", ".tsx", ".js", ".jsx"} {
		if fileExists(abs + ext) {
			return abs + ext
		}
	}
	return ""
}

// hashBytes returns a short content hash used to fingerprint copied assets.
func hashBytes(data []byte) string {
	h := fnv.New32a()
	h.Write(data)
	v := h.Sum32()
	const chars = "abcdefghijklmnopqrstuvwxyz0123456789"
	var buf [6]byte
	for i := 5; i >= 0; i-- {
		buf[i] = chars[v%36]
		v /= 36
	}
	return string(buf[:])
}
