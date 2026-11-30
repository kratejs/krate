package build

import (
	"fmt"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"sync"

	"strconv"

	"github.com/evanw/esbuild/pkg/api"
	"github.com/kratejs/krate/packages/compiler/ast"
	"github.com/kratejs/krate/packages/compiler/internal/bundler"
	"github.com/kratejs/krate/packages/compiler/internal/diag"
	"github.com/kratejs/krate/packages/compiler/internal/escape"
	"github.com/kratejs/krate/packages/compiler/internal/irtree"
)

// A real-React island runs on react and react-dom, not on the Preact alias.
// Libraries built on a React reconciler (react-three-fiber, react-konva) need
// React's internals, which Preact does not provide. The island is rendered in
// the browser only; the server emits the placeholder (and its fallback text).
// All real-React islands of a site are bundled together with code splitting,
// so react and react-dom are one shared chunk that only the pages with such an
// island load.

const islandRealSharedStem = "isr-"

// reconcilerMarkers are the dependencies that mark a package as built on a
// React reconciler, directly or through another reconciler library.
var reconcilerMarkers = []string{"react-reconciler", "@react-three/fiber", "react-konva"}

// reconcilerPkgs holds the names of packages found to be reconciler libraries
// (filled in by reactPackageOf).
var reconcilerPkgs sync.Map

// isRealReactPackage reports whether the package must run on real React: it is
// listed in react.islands, or it is built on a React reconciler.
func (b *Builder) isRealReactPackage(name string) bool {
	if name == "" {
		return false
	}
	for _, p := range b.Cfg.React.Islands {
		if p == name || strings.HasPrefix(name, strings.TrimSuffix(p, "/")+"/") {
			return true
		}
	}
	_, ok := reconcilerPkgs.Load(name)
	return ok
}

// realLibPackage returns the first (by name) package of pkgs that needs real
// React, or "".
func (b *Builder) realLibPackage(pkgs map[string]bool) string {
	names := make([]string, 0, len(pkgs))
	for p := range pkgs {
		names = append(names, p)
	}
	sort.Strings(names)
	for _, p := range names {
		if b.isRealReactPackage(p) {
			return p
		}
	}
	return ""
}

// markRealReactModules sets Real on the island modules that import a real-React
// package, and on every island module that imports a real one: a real-React
// island runs its whole module subtree on React, so it cannot contain a Preact
// island.
func (b *Builder) markRealReactModules(out map[string]*reactIslandModule, infos map[string]*reactHookInfo, resolve func(importer, spec string) string) {
	for path, im := range out {
		if in := infos[path]; in != nil && b.realLibPackage(in.libPkgs) != "" {
			im.Real = true
			im.Direct = true
		}
	}
	for changed := true; changed; {
		changed = false
		for path, im := range out {
			if im.Real {
				continue
			}
			in := infos[path]
			if in == nil {
				continue
			}
			for _, stmt := range in.m.Program.Body {
				imp, ok := stmt.(*ast.ImportStmt)
				if !ok {
					continue
				}
				if dep, ok := out[resolve(path, strings.Trim(imp.Source, "\"'"))]; ok && dep.Real {
					im.Real = true
					changed = true
					break
				}
			}
		}
	}
}

// packageNameOf returns the npm package name of a bare specifier.
func packageNameOf(spec string) string {
	parts := strings.Split(spec, "/")
	if strings.HasPrefix(spec, "@") && len(parts) >= 2 {
		return parts[0] + "/" + parts[1]
	}
	return parts[0]
}

// markRealReactImports flags the page's own bare-package imports that need
// real React, so tags of them render as real-React islands.
func (b *Builder) markRealReactImports(byLocal map[string]irtree.ExternalImport, list []irtree.ExternalImport, resolveDir string) {
	cache := map[string]bool{}
	real := func(src string) bool {
		name := packageNameOf(src)
		if v, ok := cache[name]; ok {
			return v
		}
		if dir := findNodePackage(resolveDir, name); dir != "" {
			reactPackageOf(filepath.Join(dir, "package.json"))
		}
		cache[name] = b.isRealReactPackage(name)
		return cache[name]
	}
	for i := range list {
		if real(list[i].Source) {
			list[i].RealReact = true
		}
	}
	for local, imp := range byLocal {
		if real(imp.Source) {
			imp.RealReact = true
			byLocal[local] = imp
		}
	}
}

// findNodePackage returns the installed directory of an npm package, looking
// in node_modules of dir and its ancestors.
func findNodePackage(dir, name string) string {
	for {
		cand := filepath.Join(dir, "node_modules", filepath.FromSlash(name))
		if _, err := os.Stat(filepath.Join(cand, "package.json")); err == nil {
			return cand
		}
		parent := filepath.Dir(dir)
		if parent == dir {
			return ""
		}
		dir = parent
	}
}

// realFallbackHTML is the markup a real-React island shows until React mounts:
// the text of its `client:fallback` attribute, escaped.
func realFallbackHTML(e irtree.ExternalComponent) string {
	if e.Fallback == "" {
		return ""
	}
	return escape.Text(e.Fallback)
}

const realIslandBoundaryJS = `
class KrateIslandBoundary extends React.Component {
  constructor(p) { super(p); this.state = { failed: false }; }
  static getDerivedStateFromError() { return { failed: true }; }
  componentDidCatch(e) { if (this.props && typeof this.props.onError === "function") this.props.onError(e); }
  render() {
    if (this.state.failed) return React.createElement("span", { "data-krate-island-error": "", role: "alert" }, "This component could not load.");
    return this.props.children;
  }
}
`

// realIslandGroupSource builds the entry module of the real-React islands of
// one page. It is the React counterpart of islandGroupClientSource.
func realIslandGroupSource(group []irtree.ExternalComponent, all []irtree.ExternalImport) string {
	var src strings.Builder
	src.WriteString("import * as React from \"react\";\nimport { createRoot } from \"react-dom/client\";\n")
	seen := map[string]bool{}
	for _, e := range group {
		for _, imp := range islandImportsFor(e.Subtree, all) {
			key := imp.Source + "\x00" + imp.Local
			if seen[key] {
				continue
			}
			seen[key] = true
			writeIslandImportLines(&src, []irtree.ExternalImport{imp})
		}
	}
	src.WriteString(realIslandBoundaryJS)
	src.WriteString("export function mount(only, elArg) {\n")
	for _, e := range group {
		src.WriteString(realIslandMountBlock(e))
	}
	src.WriteString("}\n")
	return src.String()
}

func realIslandMountBlock(e irtree.ExternalComponent) string {
	var src strings.Builder
	fmt.Fprintf(&src, "\nif (only === void 0 || only === %q) {\n  const el = elArg || document.querySelector('[data-krate-island=%q]');\n", e.ID, e.ID)
	src.WriteString("  if (el && el.isConnected !== false && !el.hasAttribute(\"data-krate-island-hydrated\")) {\n    try {\n")
	if e.PropsJS != "" {
		fmt.Fprintf(&src, "      const getProps=(globalThis.__krate_island_values||{})[%q];\n", e.ID)
		fmt.Fprintf(&src, "      const subscribe=(globalThis.__krate_island_subscribe||{})[%q];\n", e.ID)
		src.WriteString("      function KrateIslandData() {\n")
		src.WriteString("        const [, bump] = React.useReducer(function (n) { return n + 1; }, 0);\n")
		src.WriteString("        React.useEffect(function () { return subscribe ? subscribe(bump) : void 0; }, []);\n")
		fmt.Fprintf(&src, "        var props = typeof getProps === 'function' ? getProps() : {};\n        return (%s);\n      }\n", e.Subtree)
		src.WriteString("      var __node = React.createElement(KrateIslandData, null);\n")
	} else {
		fmt.Fprintf(&src, "      var __node = (%s);\n", e.Subtree)
	}
	src.WriteString("      var __boundary = React.createElement(KrateIslandBoundary, { onError: function (err) { console.error(\"krate real React island:\", String((err && (err.name ? err.name + \": \" : \"\")) + (err && err.message || err) || err)); el.setAttribute(\"data-krate-island-error\", \"\"); } }, __node);\n")
	src.WriteString("      var __start = typeof performance !== \"undefined\" ? performance.now() : 0;\n")
	src.WriteString("      var __root = createRoot(el);\n      __root.render(__boundary);\n")
	src.WriteString("      var __end = typeof performance !== \"undefined\" ? performance.now() : 0;\n")
	fmt.Fprintf(&src, "      (globalThis.__krate_island_hydration ||= {})[%q] = { start: __start, end: __end, ms: __end - __start };\n", e.ID)
	src.WriteString("      el.setAttribute(\"data-krate-island-hydrated\", \"\");\n")
	src.WriteString("      (globalThis.__krate_island_cleanups ||= []).push(function () { __root.unmount(); });\n")
	src.WriteString("    } catch (e) { console.error(\"krate real React island:\", String((e && (e.name ? e.name + \": \" : \"\")) + (e && e.message || e) || e)); el.setAttribute(\"data-krate-island-error\", \"\"); el.textContent = \"This component could not load.\"; }\n  }\n}\n")
	return src.String()
}

// realReactOptions returns the esbuild options shared by the validation build
// and the site-wide build of real-React islands: react and react-dom resolve to
// the project's copy (never the Preact alias), and only one copy is bundled.
// The pure-module plugin of the builds made from the options shares its
// resolutions through memo (nil for none).
func (b *Builder) realReactOptions(sink *islandCSSSink, guard *unavailableGuard, memo *resolveMemo) (api.BuildOptions, error) {
	minify := b.shouldMinifyJS()
	opts := api.BuildOptions{
		Bundle:            true,
		Write:             false,
		MinifyWhitespace:  minify,
		MinifyIdentifiers: minify,
		MinifySyntax:      minify,
		Format:            api.FormatESModule,
		Platform:          api.PlatformBrowser,
		Target:            api.ES2020,
		JSX:               api.JSXAutomatic,
		JSXImportSource:   "react",
		LogLevel:          api.LogLevelSilent,
		Define:            b.clientEnvDefines(),
		// The action plugin comes first so a "use server" module is never decided by
		// the pure-module plugin (which also backs off when another plugin claims it).
		Plugins: []api.Plugin{actionServerBundlePlugin(b.importResolver(), b.actionModules(), b.Cfg.BaseURLPath()), purePrunePluginMemo(b.Root, memo), guard.plugin(), islandCSSPlugin(sink), islandJSXPluginFor("react", b.Root, b.Cfg.BaseURLPath()), reactIslandTagsPlugin(b.Root), routerHooksPlugin(b.Root), threeRealReactPlugin(), konvaRealReactPlugin(), motionRealReactPlugin(), scrollRealReactPlugin()},
	}
	alias := map[string]string{}
	for _, name := range []string{"react", "react-dom"} {
		if dir := findNodePackage(b.Root, name); dir != "" {
			alias[name] = filepath.ToSlash(dir)
		}
	}
	if len(alias) > 0 {
		opts.Alias = alias
	}
	if err := withContextKeys(&opts, b.Root, filepath.Join(b.Cfg.OutDir, ".krate")); err != nil {
		return opts, err
	}
	withNamespaceImports(&opts)
	return opts, nil
}

// realReactMissing is the message for a project without react or react-dom.
func (b *Builder) realReactMissing(joined string) *bundleError {
	if findNodePackage(b.Root, "react") == "" || findNodePackage(b.Root, "react-dom") == "" {
		return &bundleError{Msg: "a real-React island needs react and react-dom, which are not installed in this project\n  hint: install them with `pnpm add react react-dom` (React 18.3 or newer)\n  detail: " + joined}
	}
	return nil
}

// buildRealIslandBundle bundles one page's real-React islands once to surface
// errors with the page's source location and to collect imported stylesheets.
// The output is discarded: the shipped chunks come from writeIslandBundles.
func (b *Builder) buildRealIslandBundle(src, resolveDir string, sink *islandCSSSink) error {
	guard := b.newUnavailableGuard()
	opts, err := b.realReactOptions(sink, guard, nil)
	if err != nil {
		return err
	}
	opts.Stdin = &api.StdinOptions{Contents: src, ResolveDir: resolveDir, Sourcefile: "krate-island.tsx", Loader: api.LoaderTSX}
	result := esbuildBuild(opts)
	result.Errors = append(result.Errors, guard.resultErrors(result)...)
	if len(result.Errors) == 0 {
		return nil
	}
	var msgs []string
	var loc *bundleLocation
	for _, e := range result.Errors {
		if e.Location != nil {
			file := b.esbuildFile(e.Location.File)
			msgs = append(msgs, fmt.Sprintf("%s:%d:%d: %s", file, e.Location.Line, e.Location.Column+1, e.Text))
			if loc == nil && !strings.HasPrefix(e.Location.File, "krate-island") {
				loc = &bundleLocation{File: file, Line: e.Location.Line, Col: e.Location.Column + 1}
			}
		} else {
			msgs = append(msgs, e.Text)
		}
	}
	joined := strings.Join(msgs, "\n")
	if be := b.realReactMissing(joined); be != nil {
		return be
	}
	return &bundleError{Loc: loc, Msg: "bundling real-React island:\n" + joined}
}

// realIslandFlavour returns the build of every registered real-React island
// entry, bundled into /chunks with code splitting.
func (b *Builder) realIslandFlavour(entries []islandEntry, chunksDir string) (*islandFlavour, error) {
	virtual := map[string]islandVirtualModule{}
	points := make([]api.EntryPoint, 0, len(entries))
	for _, e := range entries {
		for k, v := range e.Virtual {
			virtual[k] = v
		}
		points = append(points, api.EntryPoint{InputPath: "krate-island-entry:" + e.Name, OutputPath: e.Name})
	}
	sink := b.newIslandSink()
	guard := b.newUnavailableGuard()
	// One resolve memo for every build made from these options (see
	// buildIslandFlavours).
	opts, err := b.realReactOptions(sink, guard, &resolveMemo{})
	if err != nil {
		return nil, err
	}
	opts.AbsWorkingDir = b.Root
	opts.EntryPointsAdvanced = points
	opts.Outdir = chunksDir
	opts.EntryNames = "[name]"
	opts.ChunkNames = islandRealSharedStem + "[hash]"
	opts.Splitting = true
	opts.Plugins = append([]api.Plugin{islandEntryPlugin(entries, virtual)}, opts.Plugins...)
	names := make([]string, len(points))
	for i, p := range points {
		names[i] = p.OutputPath
	}
	return &islandFlavour{real: true, opts: opts, names: names, guard: guard, stem: islandRealSharedStem}, nil
}

// reconcilerGuardPlugin fails a Preact island bundle that pulls in
// react-reconciler, which cannot run on Preact, and names the fix.
func reconcilerGuardPlugin() api.Plugin {
	return api.Plugin{
		Name: "krate-reconciler-guard",
		Setup: func(pb api.PluginBuild) {
			pb.OnResolve(api.OnResolveOptions{Filter: `^react-reconciler(/|$)`}, func(args api.OnResolveArgs) (api.OnResolveResult, error) {
				return api.OnResolveResult{}, diag.Diagnostic{
					Message: "a library built on react-reconciler cannot run on Preact; list the package that imports it in `react: { islands: [...] }` in krate.config.ts so it runs as a real-React island",
				}.WithCode(diag.CodeIslandAsset)
			})
		},
	}
}

// Real-React boundaries: real-React components inside the server tree of an
// async page or layout. The server module is a stub that emits a
// <krate-island> carrying the serialized props (and children as a tree) with
// the fallback text inside; the shared island loader imports the boundary's
// chunk, which mounts it with react-dom. The component itself never runs on
// the server, so the package is never imported there.

// realBoundaryChunkJS is the part of a real-React boundary chunk that follows
// its entry preamble (which binds `__m`).
const realBoundaryChunkJS = `
function __resolve(name) {
  return name.split(".").reduce(function (o, k) { return o == null ? o : o[k]; }, __m);
}
export function component(name) { return __resolve(name); }
export async function mount(el) {
  var name = el.getAttribute("data-export");
  var C = __resolve(name);
  if (C == null) throw new Error("real-React module " + el.getAttribute("data-module") + " has no component export " + name);
  var raw = __krateProps(el);
  delete raw["client:fallback"];
  var loaded = {};
  loaded[el.getAttribute("data-module") + "#" + name] = C;
  await Promise.all(__krateRootRefs(raw).map(function (r) {
    return import(r.s).then(function (m) { loaded[r.m + "#" + r.e] = m.component(r.e); });
  }));
  var root = createRoot(el);
  function show(raw) {
    var props = __krateRevive(raw, React.createElement, __krateCallAction, function (m, e) { return loaded[m + "#" + e]; });
    root.render(__krateInScope(el, React.createElement(C, props)));
  }
  show(raw);
  el.setAttribute("data-krate-island-hydrated", "");
  // The island's handle (see clientIslandLoaderJS): the router re-renders the
  // same root with new server props, or unmounts it when its swap removes it.
  var current = raw;
  return {
    update: function (next) {
      delete next["client:fallback"];
      current = next;
      var miss = __krateRootRefs(next).filter(function (r) { return !loaded[r.m + "#" + r.e]; });
      if (!miss.length) return void show(next);
      return Promise.all(miss.map(function (r) {
        return import(r.s).then(function (m) { loaded[r.m + "#" + r.e] = m.component(r.e); });
      })).then(function () { if (current === next) show(next); });
    },
    unmount: function () { root.unmount(); },
  };
}
`

// registerRealBoundary adds the chunk of a real-React boundary to the
// site-wide real-React bundle and returns its URL.
func (b *Builder) registerRealBoundary(cb ClientBoundary) string {
	src := "import * as React from \"react\";\nimport { createRoot } from \"react-dom/client\";\n" +
		cb.entrySource() + clientReviveJS + clientActionCallJS + reactSlotJS + realBoundaryChunkJS
	dir := cb.resolveDir()
	name := b.islandEntryName(src, dir)
	// A package boundary's ModuleID leaves out the importer's directory, so
	// two pages can register it with different chunk names; each name is
	// kept, or the page that registered first would point at a chunk that is
	// never written.
	b.setIslandEntries("realboundary:"+cb.ModuleID+"\x00"+name, []islandEntry{{Name: name, Source: src, ResolveDir: dir, Real: true}})
	return b.islandEntryURL(name)
}

// realBoundaryStub is the server-bundle replacement of a real-React boundary.
// Each export is a placeholder component wrapped by clientBoundary, with
// children always sent as a tree and the `client:fallback` prop as the markup.
func realBoundaryStub(cb ClientBoundary) string {
	var sb strings.Builder
	sb.WriteString(boundaryStubHeader)
	realBoundaryExports(&sb, cb, nil)
	return sb.String()
}

// realBoundaryExports writes the exports of a real-React boundary, skipping
// the names already in seen.
func realBoundaryExports(sb *strings.Builder, cb ClientBoundary, seen map[string]bool) {
	if !strings.Contains(sb.String(), "__fallback =") {
		sb.WriteString("const __fallback = (C, p) => { const f = p && p[\"client:fallback\"]; return typeof f === \"string\" ? f.replace(/&/g, \"&amp;\").replace(/</g, \"&lt;\").replace(/>/g, \"&gt;\") : \"\"; };\n")
	}
	for _, name := range cb.Exports {
		if seen[name] {
			continue
		}
		if seen != nil {
			seen[name] = true
		}
		render := "__fallback"
		if tags := cb.Hints[name]; len(tags) > 0 {
			if !strings.Contains(sb.String(), "__krateHintTags }") {
				sb.WriteString("import { krateHintTags as __krateHintTags } from \"@krate/runtime/hints\";\n")
			}
			render = realBoundaryHintsJS(tags)
		}
		wrapped := fmt.Sprintf("__krateCB(%s, %s, %s, function %s() { return null; }, %s, true, true)",
			strconv.Quote(cb.ModuleID), strconv.Quote(name), strconv.Quote(cb.ChunkURL), stubFuncName(name), render)
		if name == "default" {
			fmt.Fprintf(sb, "export default %s;\n", wrapped)
		} else {
			fmt.Fprintf(sb, "export const %s = %s;\n", name, wrapped)
		}
	}
	writePassthroughExports(sb, cb, cb.Spec, seen)
}

// stubFuncName is a valid function name for an export (the name shows up in
// error messages).
func stubFuncName(export string) string {
	if export == "default" {
		return "RealReactComponent"
	}
	return export
}

// realModulePaths is the set of user modules that import a real-React package;
// the package boundaries skip them (the package is bundled in their chunk).
func realModulePaths(mods []*bundler.Module, islands map[string]*reactIslandModule) map[string]bool {
	skip := map[string]bool{}
	for _, m := range mods {
		if m == nil || m.Program == nil || m.IsEntry || m.IsExternal {
			continue
		}
		if im, ok := islands[m.Path]; ok && (im.Direct || im.Real && bundler.HasUseClientDirective(m.SourceCode)) {
			skip[m.Path] = true
		}
	}
	return skip
}

// reactIslandTagsSpec is the module that gives real-React islands the
// compiler-provided tags (Link, Image, ...) they use as globals.
const reactIslandTagsSpec = "krate-island-tags-react"

// reactIslandTagsSource implements the tags on the bundle's own react. Link
// emits the attributes of Krate's compiled <Link>; the router's delegated
// click, hover and focus handlers on the document do the navigation and
// prefetching, so they work for anchors React renders later. The base path is
// read per render from the config the page head carries.
const reactIslandTagsSource = `import * as React from "react";
const h = React.createElement;
const none = () => null;
export const Head = none, Script = none, Style = none, Icon = none;
export const Suspense = React.Suspense;
export const SyntaxHighlight = (p) => h("pre", null, h("code", null, p.children));
function basePath() {
  var bp = (globalThis.__KRATE_CFG__ || {}).basePath || "";
  if (!bp || bp === "/") return "";
  return "/" + bp.replace(/^\/+|\/+$/g, "");
}
var routerStarted = false;
// A page whose only client code is islands never ran its own hydration
// script, which is what starts the router. Start it once the first internal
// link mounts (initRouter is a no-op where the router is already running).
function startRouter() {
  if (routerStarted) return;
  routerStarted = true;
  var g = globalThis;
  if (typeof g.reinitRouter === "function") g.reinitRouter();
  else if (typeof g.initRouter === "function") g.initRouter();
}
export const Link = React.forwardRef(function Link(p, ref) {
  var { children, href, prefetch, replace, scroll, basePath: noBase, legacyBehavior, passHref, shallow, locale, as, ...rest } = p;
  if (href && typeof href === "object") href = (href.pathname || "") + (href.search || "") + (href.hash || "");
  href = href == null ? "" : String(href);
  var outside = noBase === false;
  var attrs = rest;
  var bp = basePath();
  attrs.href = bp && !outside && /^\/(?!\/)/.test(href) ? bp + href : href;
  var external = outside || /^(https?:|mailto:|tel:|#|javascript:|\/\/)/.test(href) || rest.target === "_blank" || rest.download !== undefined;
  if (external) {
    attrs["data-krate-external"] = "";
    if (outside) attrs["data-krate-no-base"] = "";
  } else {
    attrs["data-krate-link"] = "";
    if (prefetch !== false) attrs["data-prefetch"] = prefetch === "viewport" ? "viewport" : "";
    if (replace) attrs["data-krate-replace"] = "";
    if (scroll === false) attrs["data-krate-scroll"] = "false";
  }
  if (rest.target === "_blank" && !rest.rel) attrs.rel = "noopener noreferrer";
  if (ref) attrs.ref = ref;
  var internal = !external;
  React.useEffect(function () { if (internal) startRouter(); }, [internal]);
  return h("a", attrs, children);
});
export const Image = React.forwardRef(function Image(p, ref) {
  var { fill, priority, quality, placeholder, blurDataURL, unoptimized, loader, onLoadingComplete, overrideSrc, layout, objectFit, objectPosition, lazyBoundary, ...rest } = p;
  var src = rest.src;
  if (src && typeof src === "object") rest.src = src.src;
  if (fill) rest.style = Object.assign({ position: "absolute", inset: 0, width: "100%", height: "100%" }, rest.style);
  if (priority && rest.loading === undefined) rest.loading = "eager";
  if (ref) rest.ref = ref;
  return h("img", rest);
});
`

// reactIslandTagsPlugin serves reactIslandTagsSource. It holds no per-build
// state, so esbuild may call its callbacks from any goroutine.
func reactIslandTagsPlugin(root string) api.Plugin {
	const ns = "krate-island-tags-react"
	contents := reactIslandTagsSource
	return api.Plugin{
		Name: ns,
		Setup: func(pb api.PluginBuild) {
			pb.OnResolve(api.OnResolveOptions{Filter: `^krate-island-tags-react$`}, func(api.OnResolveArgs) (api.OnResolveResult, error) {
				return api.OnResolveResult{Path: ns, Namespace: ns}, nil
			})
			pb.OnLoad(api.OnLoadOptions{Filter: `.*`, Namespace: ns}, func(api.OnLoadArgs) (api.OnLoadResult, error) {
				return api.OnLoadResult{Contents: &contents, Loader: api.LoaderJS, ResolveDir: root}, nil
			})
		},
	}
}
