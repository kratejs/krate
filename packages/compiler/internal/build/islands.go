package build

import (
	_ "embed"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"regexp"
	"sort"
	"strconv"
	"strings"
	"sync"

	"github.com/evanw/esbuild/pkg/api"
	"github.com/kratejs/krate/packages/compiler/ast"
	"github.com/kratejs/krate/packages/compiler/internal/bundler"
	"github.com/kratejs/krate/packages/compiler/internal/diag"
	"github.com/kratejs/krate/packages/compiler/internal/fsutil"
	"github.com/kratejs/krate/packages/compiler/internal/inlineaction"
	"github.com/kratejs/krate/packages/compiler/internal/irtree"
	"github.com/kratejs/krate/packages/compiler/internal/jsxsrc"
	"github.com/kratejs/krate/packages/compiler/internal/lexer"
	"github.com/kratejs/krate/packages/compiler/internal/parser"
	"github.com/kratejs/krate/packages/compiler/internal/renderer"
	"github.com/kratejs/krate/packages/compiler/internal/resolver"
	"github.com/kratejs/krate/packages/compiler/internal/tsstrip"
	"github.com/kratejs/krate/packages/native/jsruntime"
)

// assets/preact-render-to-string.js is vendored from preact-render-to-string
// 6.8.2 (MIT; 6.8.1 renders nothing under Preact 11); see assets/preact-render-to-string.LICENSE.
//
//go:embed assets/preact-render-to-string.js
var islandRenderToStringJS string

// entryExternalImports collects the page's bare-package import bindings. These
// are re-emitted into an external island module so its JSX subtree resolves.
func entryExternalImports(prog *ast.Program) (map[string]irtree.ExternalImport, []irtree.ExternalImport, map[string]bool) {
	byLocal := map[string]irtree.ExternalImport{}
	var list []irtree.ExternalImport
	locals := map[string]bool{}
	seen := map[string]bool{}
	add := func(imp irtree.ExternalImport) {
		if imp.Local == "" || imp.Source == "" {
			return
		}
		key := imp.Source + "\x00" + imp.Local
		if seen[key] {
			return
		}
		seen[key] = true
		byLocal[imp.Local] = imp
		list = append(list, imp)
	}
	if prog == nil {
		return byLocal, nil, nil
	}
	for _, stmt := range prog.Body {
		imp, ok := stmt.(*ast.ImportStmt)
		if !ok {
			continue
		}
		src := strings.Trim(imp.Source, "\"'")
		if !isBarePackageImport(src) {
			// Relative/local imports cannot be re-emitted into an external
			// island; remember their bindings so the builder can warn.
			if strings.HasPrefix(src, ".") || strings.HasPrefix(src, "/") {
				if imp.Default != "" {
					locals[imp.Default] = true
				}
				if imp.Namespace != "" {
					locals[imp.Namespace] = true
				}
				for _, n := range imp.Named {
					local := n.Local
					if local == "" {
						local = n.Remote
					}
					locals[local] = true
				}
			}
			continue
		}
		if isCompatAliased(src) {
			// `react*` and Radix helpers compile against @krate/runtime directly;
			// they are not external islands.
			continue
		}
		if imp.Default != "" {
			add(irtree.ExternalImport{Source: src, Local: imp.Default, Default: true})
		}
		if imp.Namespace != "" {
			add(irtree.ExternalImport{Source: src, Local: imp.Namespace, Namespace: true})
		}
		for _, n := range imp.Named {
			local := n.Local
			if local == "" {
				local = n.Remote
			}
			add(irtree.ExternalImport{Source: src, Local: local, Remote: n.Remote})
		}
	}
	return byLocal, list, locals
}

// entryLocalImports collects relative JS/TS imports from the page module. They
// are re-emitted into an island so local React-compatible components used as
// tags inside an external subtree can be bundled with it.
func entryLocalImports(prog *ast.Program) []irtree.ExternalImport {
	if prog == nil {
		return nil
	}
	var out []irtree.ExternalImport
	seen := map[string]bool{}
	add := func(imp irtree.ExternalImport) {
		if imp.Local == "" || imp.Source == "" {
			return
		}
		key := imp.Source + "\x00" + imp.Local
		if seen[key] {
			return
		}
		seen[key] = true
		out = append(out, imp)
	}
	for _, stmt := range prog.Body {
		imp, ok := stmt.(*ast.ImportStmt)
		if !ok {
			continue
		}
		src := strings.Trim(imp.Source, "\"'")
		if !strings.HasPrefix(src, ".") && !strings.HasPrefix(src, "/") {
			continue
		}
		if isStyleAsset(src) {
			continue
		}
		if imp.Default != "" {
			add(irtree.ExternalImport{Source: src, Local: imp.Default, Default: true})
		}
		if imp.Namespace != "" {
			add(irtree.ExternalImport{Source: src, Local: imp.Namespace, Namespace: true})
		}
		for _, n := range imp.Named {
			local := n.Local
			if local == "" {
				local = n.Remote
			}
			add(irtree.ExternalImport{Source: src, Local: local, Remote: n.Remote})
		}
	}
	return out
}

// entryIslandImports is entryLocalImports plus the server actions the entry
// imports. The bundler has already replaced those imports with proxy
// constants, so an island subtree that passes an action as a prop
// (<Form action={save} />) imports it again from the "use server" module; the
// island bundle resolves that import to the same proxy.
func (b *Builder) entryIslandImports(prog *ast.Program) []irtree.ExternalImport {
	out := entryLocalImports(prog)
	return append(out, actionProxyImports(prog, b.actionModules())...)
}

// actionProxyImports maps the action proxy constants the bundler wrote in
// place of "use server" imports (const save = __krateAction("id")) back to
// imports of the action module.
func actionProxyImports(prog *ast.Program, modules map[string]map[string]string) []irtree.ExternalImport {
	if prog == nil || len(modules) == 0 {
		return nil
	}
	type export struct{ path, name string }
	byID := map[string]export{}
	for path, exports := range modules {
		for name, id := range exports {
			byID[id] = export{path, name}
		}
	}
	proxied := func(e ast.Expr) (export, bool) {
		call, ok := e.(*ast.CallExpr)
		if !ok || len(call.Args) != 1 {
			return export{}, false
		}
		if id, ok := call.Callee.(*ast.Identifier); !ok || id.Name != "__krateAction" {
			return export{}, false
		}
		lit, ok := call.Args[0].(*ast.Literal)
		if !ok || lit.Kind != ast.StringLit {
			return export{}, false
		}
		ex, ok := byID[lit.Value]
		return ex, ok
	}
	var out []irtree.ExternalImport
	for _, stmt := range prog.Body {
		vs, ok := stmt.(*ast.VarStmt)
		if !ok || vs.Kind != ast.VarConst {
			continue
		}
		for _, d := range vs.Decls {
			if d == nil || d.Name == "" || d.Init == nil {
				continue
			}
			if ex, ok := proxied(d.Init); ok {
				if ex.name == "default" {
					out = append(out, irtree.ExternalImport{Source: ex.path, Local: d.Name, Default: true})
				} else {
					out = append(out, irtree.ExternalImport{Source: ex.path, Local: d.Name, Remote: ex.name})
				}
				continue
			}
			// import * as actions: an object of proxies of one module.
			obj, ok := d.Init.(*ast.ObjectExpr)
			if !ok || len(obj.Properties) == 0 {
				continue
			}
			path := ""
			for _, p := range obj.Properties {
				if p == nil {
					path = ""
					break
				}
				ex, ok := proxied(p.Value)
				if !ok || (path != "" && ex.path != path) {
					path = ""
					break
				}
				path = ex.path
			}
			if path != "" {
				out = append(out, irtree.ExternalImport{Source: path, Local: d.Name, Namespace: true})
			}
		}
	}
	return out
}

func isStyleAsset(src string) bool {
	switch strings.ToLower(filepath.Ext(src)) {
	case ".css", ".scss", ".sass", ".less", ".styl", ".svg", ".png", ".jpg", ".jpeg", ".gif", ".webp", ".avif":
		return true
	}
	return false
}

// isCompatAliased reports whether a bare specifier resolves to Krate's own
// compatibility runtime (react/react-dom/jsx-runtime and the Radix slot helper)
// rather than to an external island.
func isCompatAliased(src string) bool {
	switch src {
	case "react", "react-dom", "react-dom/client",
		"react/jsx-runtime", "react/jsx-dev-runtime",
		"@radix-ui/react-slot":
		return true
	}
	return false
}

// isBarePackageImport reports whether src is a bare npm specifier (not a
// relative path and not a Krate virtual/workspace package).
func isBarePackageImport(src string) bool {
	if src == "" {
		return false
	}
	if strings.HasPrefix(src, ".") || strings.HasPrefix(src, "/") {
		return false
	}
	if strings.HasPrefix(src, "krate/") || strings.HasPrefix(src, "@krate/") {
		return false
	}
	return true
}

// buildIslands bundles each external subtree as its own Preact island chunk.
// It also attempts a server render for islands whose bridged props have known
// initial values, returning the HTML to inject into each placeholder.
//
// resolveDir is the page module directory: relative local imports used inside
// an island resolve from there, not from the project root.
func (b *Builder) buildIslands(owner string, exts []irtree.ExternalComponent, imports, localImports []irtree.ExternalImport, resolveDir string, prov *islandProviders, nav string) (string, string, map[string]string, *islandStyles, error) {
	if len(exts) == 0 {
		b.setIslandEntries(owner, nil)
		return "", "", nil, nil, nil
	}
	if resolveDir == "" {
		resolveDir = b.Root
	}

	if anyPreactIsland(exts) {
		stop := b.phase("islands:preact-runtime")
		_, err := b.ensurePreactShared()
		stop()
		if err != nil {
			return "", "", nil, nil, diag.Diagnostic{
				Message: "island runtime could not be built: " + err.Error(),
				Hint:    "install Preact 10.20 or newer with `pnpm add preact`, then rebuild",
			}.WithCode(diag.CodeIslandAsset)
		}
		if v := installedPreactVersion(b.Root); v != "" && versionLess(v, "10.20.0") {
			fmt.Fprintf(b.stderr(), "  %sWarning:%s preact %s is older than 10.20.0; islands use hooks and compat APIs that older releases can break\n", cYellow, cReset, v)
		}
	}
	var boot strings.Builder
	var importsJS strings.Builder
	ssrHTML := map[string]string{}
	sink := b.newIslandSink()
	allImports := append(append([]irtree.ExternalImport(nil), imports...), localImports...)

	var entries []islandEntry
	// register records the entry module of an island chunk and returns the URL
	// the page script imports. The chunk itself is written once for the whole
	// site (writeIslandBundles), so modules shared by pages are shared files.
	register := func(src string) string {
		name := b.islandEntryName(src, resolveDir)
		entries = append(entries, islandEntry{Name: name, Source: src, ResolveDir: resolveDir, Virtual: prov.virtualModules()})
		return b.islandEntryURL(name)
	}
	buildFailure := func(e irtree.ExternalComponent, err error) error {
		d := diag.Diagnostic{
			File:    e.File,
			Line:    e.Line,
			Col:     e.Col,
			Message: "island " + e.ID + " (<" + e.Local + ">) could not be built: " + err.Error(),
			Hint:    "check the island package and its local imports, then rebuild",
		}
		// The problem is in the package (or a module it imports), so
		// point there and say which page island pulled it in.
		var be *bundleError
		if errors.As(err, &be) && be.Loc != nil {
			d.File, d.Line, d.Col = be.Loc.File, be.Loc.Line, be.Loc.Col
			d.Message = "island " + e.ID + " (<" + e.Local + "> used at " + b.relPath(e.File) + ":" + strconv.Itoa(e.Line) + ":" + strconv.Itoa(e.Col) + ") could not be built: " + err.Error()
		}
		return d.WithCode(diag.CodeIslandAsset)
	}

	chunkURL := map[string]string{}
	var reactGroup, realGroup, eagerGroup []irtree.ExternalComponent
	// The hints renders of every real-React island are built in one batch.
	hintJobs := map[string]*roundJob{}
	var hintWait []*roundJob
	for _, e := range exts {
		if e.Subtree != "" && e.RealReact {
			if j := b.realIslandHintsJob(e, islandImportsFor(e.Subtree, allImports), resolveDir); j != nil {
				hintJobs[e.ID] = j
				hintWait = append(hintWait, j)
			}
		}
	}
	stopHints := b.phase("islands:real-hints")
	b.rounds.wait(hintWait...)
	stopHints()
	for _, e := range exts {
		if e.Subtree == "" {
			continue
		}
		if e.RealReact {
			// Client-rendered on real React; the server emits the fallback.
			realGroup = append(realGroup, e)
			fb := realFallbackHTML(e) + realHintsHead(realHintsOutput(hintJobs[e.ID]))
			if fb != "" {
				ssrHTML[e.ID] = fb
			}
			continue
		}
		used := islandImportsFor(e.Subtree, allImports)
		if e.ReactIsland {
			// Bundled together below so module-level state is shared.
			reactGroup = append(reactGroup, e)
		} else {
			clientSrc := b.islandClientSource(e, used, prov)
			stop := b.phase("islands:client-check")
			_, err := b.buildIslandBundle(clientSrc, resolveDir, false, nil, sink, prov)
			stop()
			if err != nil {
				return "", "", nil, nil, buildFailure(e, err)
			}
			if e.Hydrate == "" {
				eagerGroup = append(eagerGroup, e)
			} else {
				chunkURL[e.ID] = register(clientSrc)
			}
		}

		if e.ClientOnly || (!e.ReactIsland && isCSSInJSPackage(e.Source)) {
			b.printIslandWarning(e, diag.CodeIslandClientOnly, "island "+e.ID+" (<"+e.Local+">) is client-only: its CSS-in-JS library creates styles in the browser", "use CSS modules or Tailwind for content that must be styled before JavaScript loads")
			continue
		}
		if !e.SSRPropsKnown {
			b.printIslandWarning(e, diag.CodeIslandClientOnly, "island "+e.ID+" (<"+e.Local+">) stays client-only: a bridged prop has no build-time initial value", "pass build-time initial values, or keep the island client-only intentionally")
			continue
		}
		ssrSrc := b.islandSSRSource(e, used, prov)
		stop := b.phase("islands:ssr")
		html, err := b.buildIslandSSR(ssrSrc, resolveDir, sink, prov, nav)
		stop()
		if err != nil {
			hint := "fix the browser-only dependency or keep the island client-only intentionally"
			if strings.Contains(strings.ToLower(err.Error()), "provider") {
				// A provider in a layout is a Krate component; islands are
				// separate Preact trees and do not see it.
				hint = "a missing provider must be rendered inside the island (in the module that uses the hook), not in a layout; " + hint
			}
			reason, hint := islandSSRReason(err.Error(), hint)
			b.printIslandWarning(e, diag.CodeIslandClientOnly, "island "+e.ID+" stays client-only: server render failed: "+reason, hint)
			continue
		}
		ssrHTML[e.ID] = html
	}
	if len(reactGroup) > 0 {
		groupSrc := b.islandGroupClientSource(reactGroup, allImports, prov)
		stop := b.phase("islands:client-check")
		_, err := b.buildIslandBundle(groupSrc, resolveDir, false, nil, sink, prov)
		stop()
		if err != nil {
			return "", "", nil, nil, buildFailure(reactGroup[0], err)
		}
		url := register(groupSrc)
		for _, e := range reactGroup {
			chunkURL[e.ID] = url
		}
	}
	// The islands a page mounts on load share one entry. Esbuild splits a
	// code-split build by the set of entries that reach each module, so one
	// entry per island cut the modules these islands share into a chunk for
	// every combination of them (24 islands on one page made 45 shared
	// chunks, 13 of them under 1 kB), all fetched together anyway. Grouped,
	// a split only falls where pages (or deferred islands) differ. Folding
	// small chunks into an importer after the build would not help: such a
	// chunk exists only because several entries reach it, so a fold would
	// copy its code (and module state) into each. An island
	// with client:visible or client:idle keeps its own entry so its code
	// still waits; a lone island keeps the entry other pages share.
	switch len(eagerGroup) {
	case 0:
	case 1:
		e := eagerGroup[0]
		chunkURL[e.ID] = register(b.islandClientSource(e, islandImportsFor(e.Subtree, allImports), prov))
	default:
		url := register(b.islandGroupClientSource(eagerGroup, allImports, prov))
		for _, e := range eagerGroup {
			chunkURL[e.ID] = url
		}
	}
	if len(realGroup) > 0 {
		groupSrc := realIslandGroupSource(realGroup, allImports)
		stop := b.phase("islands:real-check")
		err := b.buildRealIslandBundle(groupSrc, resolveDir, sink)
		stop()
		if err != nil {
			return "", "", nil, nil, buildFailure(realGroup[0], err)
		}
		name := b.islandEntryName(groupSrc, resolveDir)
		entries = append(entries, islandEntry{Name: name, Source: groupSrc, ResolveDir: resolveDir, Real: true})
		url := b.islandEntryURL(name)
		for _, e := range realGroup {
			chunkURL[e.ID] = url
		}
	}
	for _, e := range exts {
		if url, ok := chunkURL[e.ID]; ok {
			importsJS.WriteString(islandBootLine(e, url))
		}
	}

	stopStyles := b.phase("islands:styles")
	styles, err := b.buildIslandStyles(sink)
	stopStyles()
	if err != nil {
		return "", "", nil, nil, err
	}
	b.setIslandEntries(owner, entries)
	if b.sourceLocations() {
		b.markIslandCallSites(exts, ssrHTML)
	}
	return boot.String(), importsJS.String(), ssrHTML, styles, nil
}

// islandBootLine is the page script statement that loads an island chunk and
// mounts the island: at load by default, when the placeholder scrolls into
// view for client:visible, or when the browser is idle for client:idle.
func islandBootLine(e irtree.ExternalComponent, url string) string {
	// A deferred island's chunk must not be preloaded (the page-level preload
	// scan matches whole "/chunks/x.js" literals), so its URL is built in two
	// parts.
	lit := strconv.Quote(url)
	dir := ""
	if e.Hydrate != "" {
		cut := strings.LastIndex(url, "/")
		dir = "var d=" + strconv.Quote(url[:cut]) + ";"
		lit = "d+" + strconv.Quote(url[cut:])
	}
	// The placeholder is looked up when the page script runs, not when the
	// chunk arrives: after a client-side navigation the ids repeat on the next
	// page, and a late chunk must not mount into that page's placeholder.
	sel := "[data-krate-island=" + e.ID + "]"
	load := "import(" + lit + ").then(function(m){m.mount(" + strconv.Quote(e.ID) + ",el);}).catch(function(e){ console.error(\"krate external island:\", e); });"
	switch e.Hydrate {
	case "idle":
		return "(function(){" + dir + "var el=document.querySelector('" + sel + "');var go=function(){" + load + "};if(typeof requestIdleCallback===\"function\")requestIdleCallback(go,{timeout:2000});else setTimeout(go,200);})();\n"
	case "visible":
		return "(function(){" + dir + "var el=document.querySelector('" + sel + "');var go=function(){" + load + "};" +
			"if(!el||typeof IntersectionObserver!==\"function\"){go();return;}" +
			"var t=el.firstElementChild,block=false;" +
			"if(!t||getComputedStyle(t).display===\"contents\"){el.style.display=\"block\";t=el;block=true;}" +
			"var io=new IntersectionObserver(function(es){for(var i=0;i<es.length;i++){if(es[i].isIntersecting){io.disconnect();if(block)el.style.display=\"contents\";go();return;}}},{rootMargin:\"200px\"});" +
			"io.observe(t);})();\n"
	}
	return "(function(){var el=document.querySelector('" + sel + "');" + load + "})();\n"
}

// printIslandWarning emits a source-located island diagnostic. The build
// package owns the asset failure, but the source position comes from the IR.
func (b *Builder) printIslandWarning(e irtree.ExternalComponent, code diag.Code, msg, hint string) {
	msg = strings.Replace(msg, "(<"+reactIslandPageLocal+">)", "(the page component)", 1)
	d := diag.Diagnostic{
		File: e.File, Line: e.Line, Col: e.Col,
		Message: msg, Hint: hint, Severity: diag.SeverityWarning,
	}.WithCode(code)
	if !b.repeats.first(d.Error()+"\x00"+d.Hint, string(code)+" warning for "+b.relPath(e.File)+":"+strconv.Itoa(e.Line)) {
		return
	}
	fmt.Fprintf(b.stderr(), "  %sWarning:%s %s\n", cYellow, cReset, d.Error())
	if d.Hint != "" {
		fmt.Fprintf(b.stderr(), "      hint: %s\n", d.Hint)
	}
}

// islandImportsFor keeps the bindings the subtree references: JSX tags as
// well as values read in prop expressions (calls, identifiers). Names that
// only appear in strings, comments or as property names are not references.
// The external root is always present, and local components used as tags are
// included so esbuild can compile them into the island.
func islandImportsFor(subtree string, imports []irtree.ExternalImport) []irtree.ExternalImport {
	refs := islandSubtreeRefs(subtree)
	var out []irtree.ExternalImport
	seen := map[string]bool{}
	for _, imp := range imports {
		if imp.Local == "" {
			continue
		}
		if refs != nil {
			if !refs[imp.Local] {
				continue
			}
		} else if !strings.Contains(subtree, "<"+imp.Local) {
			continue
		}
		key := imp.Source + "\x00" + imp.Local
		if seen[key] {
			continue
		}
		seen[key] = true
		out = append(out, imp)
	}
	return out
}

// islandSubtreeRefs returns the identifiers a serialized island subtree
// references, or nil when it does not parse (callers then fall back to tag
// matching).
func islandSubtreeRefs(subtree string) map[string]bool {
	p := parser.New(lexer.New("(" + subtree + ")").Tokenize())
	prog := p.ParseProgram()
	if prog == nil || len(p.Errors()) > 0 {
		return nil
	}
	// Non-computed member properties (`x.name`) are not references.
	props := map[*ast.Identifier]bool{}
	irtree.WalkAST(prog, func(n any) bool {
		if m, ok := n.(*ast.MemberExpr); ok && !m.Computed {
			if id, ok := m.Property.(*ast.Identifier); ok {
				props[id] = true
			}
		}
		return true
	})
	refs := map[string]bool{}
	irtree.WalkAST(prog, func(n any) bool {
		switch x := n.(type) {
		case *ast.Identifier:
			if !props[x] {
				refs[x.Name] = true
			}
		case *ast.JSXOpening:
			name, _, _ := strings.Cut(x.Name, ".")
			refs[name] = true
		}
		return true
	})
	return refs
}

func writeIslandImportLines(sb *strings.Builder, imports []irtree.ExternalImport) {
	for _, imp := range imports {
		switch {
		case imp.Namespace:
			fmt.Fprintf(sb, "import * as %s from %q;\n", imp.Local, imp.Source)
		case imp.Default:
			fmt.Fprintf(sb, "import %s from %q;\n", imp.Local, imp.Source)
		default:
			// An island is bundled from the original sources, which still
			// export the name the bundler may have moved (bundler.OriginalName).
			remote := imp.Remote
			if remote == "" {
				remote = imp.Local
			}
			remote = bundler.OriginalName(remote)
			if remote != imp.Local {
				fmt.Fprintf(sb, "import { %s as %s } from %q;\n", remote, imp.Local, imp.Source)
			} else {
				fmt.Fprintf(sb, "import { %s } from %q;\n", imp.Local, imp.Source)
			}
		}
	}
}

const islandBoundaryJS = `
class KrateIslandBoundary extends Component {
  constructor(p) { super(p); this.state = { failed: false }; }
  static getDerivedStateFromError() { return { failed: true }; }
  componentDidCatch(e) { if (this.props && typeof this.props.onError === "function") this.props.onError(e); }
  render() {
    if (this.state.failed) return h("span", { "data-krate-island-error": "", role: "alert" }, "This component could not load.");
    return this.props.children;
  }
}
`

func (b *Builder) islandClientSource(e irtree.ExternalComponent, imports []irtree.ExternalImport, prov *islandProviders) string {
	var src strings.Builder
	src.WriteString("import { Component, Fragment, h, hydrate, render } from \"preact\";\n")
	src.WriteString(prov.importLines())
	writeIslandImportLines(&src, imports)
	src.WriteString(islandBoundaryJS)
	src.WriteString("export function mount(only, elArg) {\n")
	src.WriteString(islandMountBlock(e, prov))
	src.WriteString("}\n")
	return src.String()
}

// islandGroupClientSource builds one module for several islands. Islands that
// run the project's own modules (React libraries with module-level state, such
// as a zustand store) must share one copy of those modules, which separate
// chunks would not.
func (b *Builder) islandGroupClientSource(group []irtree.ExternalComponent, all []irtree.ExternalImport, prov *islandProviders) string {
	var src strings.Builder
	src.WriteString("import { Component, Fragment, h, hydrate, render } from \"preact\";\n")
	src.WriteString(prov.importLines())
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
	src.WriteString(islandBoundaryJS)
	src.WriteString("export function mount(only, elArg) {\n")
	for _, e := range group {
		src.WriteString(islandMountBlock(e, prov))
	}
	src.WriteString("}\n")
	return src.String()
}

func islandMountBlock(e irtree.ExternalComponent, prov *islandProviders) string {
	var src strings.Builder
	fmt.Fprintf(&src, "\nif (only === void 0 || only === %q) {\n  const el = elArg || document.querySelector('[data-krate-island=%q]');\n", e.ID, e.ID)
	src.WriteString("  if (el && el.isConnected !== false && !el.hasAttribute(\"data-krate-island-hydrated\")) {\n    try {\n")
	if e.PropsJS != "" {
		fmt.Fprintf(&src, "      const getProps=(globalThis.__krate_island_values||{})[%q];\n", e.ID)
		fmt.Fprintf(&src, "      const subscribe=(globalThis.__krate_island_subscribe||{})[%q];\n", e.ID)
		src.WriteString("      class KrateIslandData extends Component {\n")
		src.WriteString("        constructor(p){super(p);this.state={v:0};}\n")
		src.WriteString("        componentDidMount(){var self=this;if(subscribe)this._off=subscribe(function(){self.setState({v:self.state.v+1});});}\n")
		src.WriteString("        componentWillUnmount(){if(this._off)this._off();}\n")
		fmt.Fprintf(&src, "        render(){var props=typeof getProps==='function'?getProps():{};return (%s);}\n", e.Subtree)
		src.WriteString("      }\n")
		src.WriteString("      var __vnode=h(KrateIslandData,{});\n")
	} else {
		fmt.Fprintf(&src, "      var __vnode=(%s);\n", e.Subtree)
	}
	src.WriteString(prov.wrapVNodeJS("__vnode"))
	src.WriteString("      var __boundary=h(KrateIslandBoundary,{onError:function(err){console.error(\"krate external island:\",String((err&&(err.name?err.name+\": \":\"\"))+(err&&err.message||err)||err));el.setAttribute(\"data-krate-island-error\",\"\");}},__vnode);\n")
	fmt.Fprintf(&src, "      el.__krateIds=%q;\n", e.ID)
	src.WriteString("      var __start=typeof performance!==\"undefined\"?performance.now():0;\n")
	// A render over markup made without the page's path patches it (see
	// islandRerenderMarker).
	src.WriteString("      var __re=el.firstChild&&el.firstChild.nodeName===\"TEMPLATE\"&&el.firstChild.hasAttribute(\"data-krate-rerender\");\n")
	src.WriteString("      if (__re) el.removeChild(el.firstChild);\n")
	src.WriteString("      if (!__re && el.childNodes && el.childNodes.length) hydrate(__boundary,el); else render(__boundary,el);\n")
	src.WriteString("      var __end=typeof performance!==\"undefined\"?performance.now():0;\n")
	fmt.Fprintf(&src, "      (globalThis.__krate_island_hydration ||= {})[%q]={start:__start,end:__end,ms:__end-__start};\n", e.ID)
	src.WriteString("      el.setAttribute(\"data-krate-island-hydrated\",\"\");\n")
	src.WriteString("      (globalThis.__krate_island_cleanups ||= []).push(function(){ render(null, el); });\n")
	src.WriteString("    } catch (e) { console.error(\"krate external island:\", String((e&&(e.name?e.name+\": \":\"\"))+(e&&e.message||e)||e)); el.setAttribute(\"data-krate-island-error\", \"\"); el.textContent = \"This component could not load.\"; }\n  }\n}\n")
	return src.String()
}

func (b *Builder) islandSSRSource(e irtree.ExternalComponent, imports []irtree.ExternalImport, prov *islandProviders) string {
	var src strings.Builder
	src.WriteString("import { h, Fragment } from \"preact\";\n")
	src.WriteString("import renderToString from \"preact-render-to-string\";\n")
	src.WriteString(prov.importLines())
	writeIslandImportLines(&src, imports)
	props := e.SSRPropsJS
	if props == "" {
		props = "{}"
	}
	fmt.Fprintf(&src, "\nconst props = %s;\n", props)
	src.WriteString("function __krateIdRoot(v, id) { if (v && typeof v == \"object\") v.__m = [id, 0]; return v; }\n")
	src.WriteString("globalThis.__krate_island_html = \"\";\nglobalThis.__krate_island_ssr_error = \"\";\nglobalThis.__krate_island_hints = new Set();\n")
	fmt.Fprintf(&src, "const __krateIds = %q;\n", e.ID)
	src.WriteString("try { globalThis.__krate_island_html = renderToString(__krateIdRoot(")
	src.WriteString(prov.wrapExprJS(e.Subtree))
	src.WriteString(", __krateIds)); } catch (e) { globalThis.__krate_island_ssr_error = String((e && (e.name ? e.name + \": \" : \"\") + (e.message || e)) || e) + \"\\n\" + String((e && e.stack) || \"\"); }\n")
	src.WriteString(islandHintsHeadJS)
	return src.String()
}

// islandHintsHeadJS appends the resource hints (react-dom preload, preinit,
// ...) the server render recorded, each in its own <krate-head> wrapper, so
// they reach the page head like a <Head> tag and repeat only once per page.
const islandHintsHeadJS = "for (const t of globalThis.__krate_island_hints) globalThis.__krate_island_html += \"<krate-head>\" + t + \"</krate-head>\";\n"

// islandAlias maps React to the project's single Preact installation. Server
// rendering uses absolute module paths so packages inside node_modules and the
// embedded preact-render-to-string module all share one Preact instance.
func islandAlias(root string, ssr bool) map[string]string {
	if !ssr {
		return map[string]string{
			"react":                 "preact/compat",
			"react-dom":             "preact/compat",
			"react-dom/client":      "preact/compat",
			"react/jsx-runtime":     "preact/jsx-runtime",
			"react/jsx-dev-runtime": "preact/jsx-runtime",
		}
	}
	preact := findPreactDir(root)
	if preact == "" {
		preact = filepath.Join(root, "node_modules", "preact")
	}
	compat := preactEntry(preact, "./compat", "compat/dist/compat.module.js")
	jsx := preactEntry(preact, "./jsx-runtime", "jsx-runtime/dist/jsxRuntime.module.js")
	hooks := preactEntry(preact, "./hooks", "hooks/dist/hooks.module.js")
	core := preactEntry(preact, ".", "dist/preact.module.js")
	return map[string]string{
		"react":                 compat,
		"react-dom":             compat,
		"react-dom/client":      compat,
		"react/jsx-runtime":     jsx,
		"react/jsx-dev-runtime": jsx,
		"preact":                core,
		"preact/compat":         compat,
		"preact/jsx-runtime":    jsx,
		"preact/hooks":          hooks,
	}
}

// findPreactDir returns the installed preact package directory: the project's
// node_modules first, then those of its ancestors (a hoisted workspace
// install). Empty when preact is not installed.
func findPreactDir(root string) string {
	dir := root
	for {
		cand := filepath.Join(dir, "node_modules", "preact")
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

// preactEntry returns the absolute file a preact subpath ("." , "./compat",
// "./hooks", "./jsx-runtime") resolves to. Preact 10 ships dist/*.module.js
// and Preact 11 ships *.mjs, so the file comes from the package's own
// "exports" map; legacy is the Preact 10 path, used when the map is absent.
func preactEntry(preactDir, subpath, legacy string) string {
	file := legacy
	if data, err := os.ReadFile(filepath.Join(preactDir, "package.json")); err == nil {
		var pkg struct {
			Exports map[string]json.RawMessage `json:"exports"`
		}
		if json.Unmarshal(data, &pkg) == nil {
			if raw, ok := pkg.Exports[subpath]; ok {
				if target := exportTarget(raw); target != "" {
					file = strings.TrimPrefix(target, "./")
				}
			}
		}
	}
	return filepath.ToSlash(filepath.Join(preactDir, filepath.FromSlash(file)))
}

// exportTarget picks the plain-file target of one "exports" entry: a string,
// or the "import"/"default" condition of an object.
func exportTarget(raw json.RawMessage) string {
	var str string
	if json.Unmarshal(raw, &str) == nil {
		return str
	}
	var cond map[string]json.RawMessage
	if json.Unmarshal(raw, &cond) != nil {
		return ""
	}
	for _, key := range []string{"browser", "import", "default"} {
		if v, ok := cond[key]; ok {
			if t := exportTarget(v); t != "" {
				return t
			}
		}
	}
	return ""
}

// bundleLocation is a source position reported by esbuild inside a package or
// module the island pulls in.
type bundleLocation struct {
	File      string
	Line, Col int
}

// bundleError is an island bundling failure; Loc is where esbuild found the
// problem (the package file), when it reported one.
type bundleError struct {
	Loc *bundleLocation
	Msg string
}

func (e *bundleError) Error() string { return e.Msg }

// esbuildFile turns a path esbuild reported (relative to the process working
// directory) into a project-relative slash path.
func (b *Builder) esbuildFile(file string) string {
	cwd, _ := os.Getwd()
	return esbuildRelFile(b.Root, cwd, file)
}

// esbuildRelFile makes a path esbuild reported (relative to base, its working
// directory) relative to the project root.
func esbuildRelFile(root, base, file string) string {
	if !filepath.IsAbs(file) && base != "" {
		file = filepath.Join(base, file)
	}
	if rel, err := filepath.Rel(root, file); err == nil && rel != ".." && !strings.HasPrefix(rel, ".."+string(filepath.Separator)) {
		return filepath.ToSlash(rel)
	}
	return filepath.ToSlash(file)
}

type islandBundleMemo struct {
	done chan struct{}
	out  []byte
	err  error
	sink *islandCSSSink
}

func (b *Builder) buildIslandBundle(src, resolveDir string, ssr bool, plugin *api.Plugin, sink *islandCSSSink, prov *islandProviders) ([]byte, error) {
	if prov == nil && (plugin == nil || ssr) {
		key := src + "\x00" + resolveDir + "\x00"
		if ssr {
			key += "1"
		} else {
			key += "0"
		}
		b.islandBundleMu.Lock()
		if b.islandBundleCache == nil {
			b.islandBundleCache = map[string]*islandBundleMemo{}
		}
		if memo, ok := b.islandBundleCache[key]; ok {
			b.islandBundleMu.Unlock()
			<-memo.done
			if memo.err == nil && sink != nil {
				sink.mergeFrom(memo.sink)
			}
			return memo.out, memo.err
		}
		memo := &islandBundleMemo{done: make(chan struct{}), sink: b.newIslandSink()}
		b.islandBundleCache[key] = memo
		b.islandBundleMu.Unlock()

		out, err := b.buildIslandBundleUncached(src, resolveDir, ssr, plugin, memo.sink, nil)
		memo.out = out
		memo.err = err
		close(memo.done)
		if err == nil && sink != nil {
			sink.mergeFrom(memo.sink)
		}
		return out, err
	}
	return b.buildIslandBundleUncached(src, resolveDir, ssr, plugin, sink, prov)
}

func (b *Builder) buildIslandBundleUncached(src, resolveDir string, ssr bool, plugin *api.Plugin, sink *islandCSSSink, prov *islandProviders) ([]byte, error) {
	guard := b.newUnavailableGuard()
	pureMemo := b.getPureMemo()
	if ssr {
		pureMemo = b.getPureSSRMemo()
	}
	opts := api.BuildOptions{
		Stdin: &api.StdinOptions{
			Contents:   src,
			ResolveDir: resolveDir,
			Sourcefile: "krate-island.tsx",
			Loader:     api.LoaderTSX,
		},
		Bundle:            true,
		Write:             false,
		MinifyWhitespace:  b.shouldMinifyJS(),
		MinifyIdentifiers: b.shouldMinifyJS(),
		MinifySyntax:      b.shouldMinifyJS(),
		Format:            api.FormatESModule,
		Platform:          api.PlatformBrowser,
		Target:            api.ES2020,
		// The automatic runtime imports from preact/jsx-runtime in every module,
		// so island modules need no `h` in scope. A module's own
		// `@jsxImportSource` pragma (emotion) still takes precedence.
		JSX:             api.JSXAutomatic,
		JSXImportSource: "preact",
		LogLevel:        api.LogLevelSilent,
		Define:          b.clientEnvDefines(),
		Alias:           islandAlias(b.Root, ssr),
		Plugins:         []api.Plugin{preactIslandActionPlugin(b.importResolver(), b.actionModules(), b.Cfg.BaseURLPath()), purePrunePluginMemo(b.Root, pureMemo), guard.plugin(), islandCSSPlugin(sink), b.islandJSX("preact"), islandTagsPlugin(b.Root), reconcilerGuardPlugin(), reactDOMHintsPlugin(b.Root), reactCompatPluginFor(b.Root, ssr), routerHooksPlugin(b.Root), threeIslandPlugin(), konvaIslandPlugin(), motionIslandPlugin(), scrollIslandPlugin()},
	}
	if prov != nil {
		opts.Plugins = append(opts.Plugins, islandEntryPlugin(nil, prov.virtualModules()))
	}
	if ssr {
		opts.Format = api.FormatIIFE
		opts.Platform = api.PlatformBrowser
		opts.Define = vendorImportMetaDefines(opts.Define)
		opts.Banner = map[string]string{"js": vendorImportMetaBanner}
		opts.Stdin.Sourcefile = "krate-island-ssr.tsx"
		if plugin != nil {
			opts.Plugins = append(opts.Plugins, *plugin)
		}
		// A CommonJS dependency (use-sync-external-store/shim, which Radix's
		// hydration check reads) must see the same server React as the
		// island's own imports, as in the request-time render.
		opts.Plugins = append(opts.Plugins, preactRequirePlugin(true))
	} else {
		opts.External = []string{"preact", "preact/compat", "preact/hooks", "preact/jsx-runtime"}
		opts.Plugins = append(opts.Plugins, islandRequirePlugin())
	}
	result := esbuildBuild(opts)
	result.Errors = append(result.Errors, guard.resultErrors(result)...)
	if len(result.Errors) > 0 {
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
		if findPreactDir(b.Root) == "" && strings.Contains(joined, "preact") {
			return nil, &bundleError{Loc: loc, Msg: fmt.Sprintf("external React components require Preact, which is not installed in this project\n  hint: install it with `pnpm add preact` (or `npm install preact`)\n  detail: %s", joined)}
		}
		return nil, &bundleError{Loc: loc, Msg: "bundling external React island:\n" + joined}
	}
	if len(result.OutputFiles) == 0 {
		return nil, fmt.Errorf("external React island produced no output")
	}
	return result.OutputFiles[0].Contents, nil
}

// islandJSX compiles the project's own JSX modules for importSource
// ("preact", or "react" for real-React islands). The project tsconfig usually
// says `jsxImportSource: "@krate/runtime"`, which esbuild applies to every
// module under it, so the JSX options are given per module instead. A
// module's own `@jsxImportSource` pragma still wins. It writes this build's
// dev source locations into them and replaces inline server actions with
// action proxies (see hoistIslandInlineActions).
func (b *Builder) islandJSX(importSource string) api.Plugin {
	srcRoot := ""
	if b.sourceLocations() {
		srcRoot = b.Root
	}
	return islandJSXPluginFor(importSource, b.Root, b.Cfg.BaseURLPath(), srcRoot)
}

// islandJSXPluginFor is islandJSX without a Builder. A non-empty srcRoot
// writes dev source locations into the project's own modules under it (see
// jsxsrc).
func islandJSXPluginFor(importSource, root, basePath, srcRoot string) api.Plugin {
	return api.Plugin{
		Name: "krate-island-jsx",
		Setup: func(pb api.PluginBuild) {
			pb.OnResolve(api.OnResolveOptions{Filter: `^` + islandActionModule + `$`}, func(api.OnResolveArgs) (api.OnResolveResult, error) {
				return api.OnResolveResult{Path: islandActionModule, Namespace: "krate-island-action"}, nil
			})
			pb.OnLoad(api.OnLoadOptions{Filter: `.*`, Namespace: "krate-island-action"}, func(api.OnLoadArgs) (api.OnLoadResult, error) {
				src := islandActionHelperSource(basePath, importSource == "preact")
				return api.OnLoadResult{Contents: &src, Loader: api.LoaderJS}, nil
			})
			pb.OnLoad(api.OnLoadOptions{Filter: `\.[jt]sx$`, Namespace: "file"}, func(args api.OnLoadArgs) (api.OnLoadResult, error) {
				if strings.Contains(filepath.ToSlash(args.Path), "/node_modules/") {
					return api.OnLoadResult{}, nil
				}
				data, err := os.ReadFile(args.Path)
				if err != nil {
					return api.OnLoadResult{}, err
				}
				loader := api.LoaderTSX
				if strings.HasSuffix(args.Path, ".jsx") {
					loader = api.LoaderJSX
				}
				source := string(data)
				// Source locations first: they record offsets in the file as
				// written. Inline action ids do not depend on offsets.
				if srcRoot != "" {
					if rel, ok := jsxsrc.RelPath(srcRoot, args.Path); ok {
						source = jsxsrc.InjectSource(args.Path, source, rel)
					}
				}
				source, err = hoistIslandInlineActions(root, args.Path, source)
				if err != nil {
					return api.OnLoadResult{}, err
				}
				if importSource == "preact" {
					source = injectIslandTags(source)
				} else if importSource == "react" {
					source = injectIslandTagsFrom(source, reactIslandTagsSpec)
				}
				res := api.Transform(tsstrip.BlankTierDecorators(args.Path, source), api.TransformOptions{
					Loader:          loader,
					Sourcefile:      args.Path,
					JSX:             api.JSXAutomatic,
					JSXImportSource: importSource,
					TsconfigRaw:     `{"compilerOptions":{"jsx":"react-jsx","jsxImportSource":"` + importSource + `"}}`,
					Target:          api.ES2020,
					LogLevel:        api.LogLevelSilent,
				})
				if len(res.Errors) > 0 {
					return api.OnLoadResult{Errors: res.Errors, Warnings: res.Warnings}, nil
				}
				code := string(res.Code)
				return api.OnLoadResult{Contents: &code, Loader: api.LoaderJS, ResolveDir: filepath.Dir(args.Path), Warnings: res.Warnings}, nil
			})
		},
	}
}

// reactDOMHintsPlugin gives `react-dom` imports of Preact builds the React 19
// resource hints (preload, preinit, preconnect, prefetchDNS, preloadModule,
// preinitModule) next to everything preact/compat provides. In the browser they
// add the tag to the head; while the server renders they record it for the
// head of the response. require() calls are left to islandRequirePlugin.
func reactDOMHintsPlugin(root string) api.Plugin {
	return api.Plugin{
		Name: "krate-react-dom-hints",
		Setup: func(pb api.PluginBuild) {
			pb.OnResolve(api.OnResolveOptions{Filter: `^react-dom$`}, func(args api.OnResolveArgs) (api.OnResolveResult, error) {
				if args.Kind == api.ResolveJSRequireCall {
					return api.OnResolveResult{}, nil
				}
				// One module per path: an importer that needs the extras gets
				// its own, or the first importer would decide for all.
				path := "react-dom"
				if mentions(args.Importer, reactDOMExtraRe) {
					path = "react-dom+extras"
				}
				return api.OnResolveResult{Path: path, Namespace: "krate-react-dom"}, nil
			})
			pb.OnLoad(api.OnLoadOptions{Filter: `.*`, Namespace: "krate-react-dom"}, func(args api.OnLoadArgs) (api.OnLoadResult, error) {
				names := []string{"preload", "preinit", "preconnect", "prefetchDNS", "preloadModule", "preinitModule"}
				list := strings.Join(names, ", ")
				contents := "export * from \"preact/compat\";\nimport __compat from \"preact/compat\";\n"
				if hints := resolver.NodeModule(root, "@krate/runtime/hints"); hints != "" {
					contents += "import { " + list + " } from " + strconv.Quote(filepath.ToSlash(hints)) + ";\nexport { " + list + " };\n"
				} else {
					for _, n := range names {
						contents += "export function " + n + "() {}\n"
					}
				}
				extra := ""
				if args.Path == "react-dom+extras" {
					extra = reactCompatDOMExtras(root, &contents)
				}
				contents += "export default { ...__compat, " + list + extra + " };\n"
				return api.OnLoadResult{Contents: &contents, Loader: api.LoaderJS, ResolveDir: root}, nil
			})
		},
	}
}

var (
	reactExtraRe    = regexp.MustCompile(`\b(useOptimistic|useActionState|useFormState|useEffectEvent|startTransition|useTransition)\b|\b(use|cache)\s*[(,}]|\.(use|cache)\b`)
	reactDOMExtraRe = regexp.MustCompile(`\b(useFormStatus|useFormState|requestFormReset)\b`)
)

// mentions reports whether the source file at path matches re. Paths that are
// not files (virtual modules, stdin) never match.
func mentions(path string, re *regexp.Regexp) bool {
	if !filepath.IsAbs(path) {
		return false
	}
	info, err := os.Stat(path)
	if err != nil {
		return false
	}
	key := mentionKey{path, re}
	if v, ok := mentionsCache.Load(key); ok {
		if e := v.(mentionEntry); e.mtimeNS == info.ModTime().UnixNano() && e.size == info.Size() {
			return e.hit
		}
	}
	src, err := os.ReadFile(path)
	hit := err == nil && re.Match(src)
	mentionsCache.Store(key, mentionEntry{mtimeNS: info.ModTime().UnixNano(), size: info.Size(), hit: hit})
	return hit
}

type mentionKey struct {
	path string
	re   *regexp.Regexp
}

// mentionsCache holds mentions results while a file keeps its modification
// time and size: every bundle of a build asks about the same files.
var mentionsCache sync.Map

// reactCompatExtraNames are the React 19 APIs preact/compat lacks, plus the
// ones whose compat versions cannot join an async action.
var reactCompatExtraNames = []string{"useOptimistic", "useActionState", "use", "cache", "useEffectEvent", "startTransition", "useTransition"}

// reactCompatDOMExtras appends the react-dom additions (useFormStatus,
// useFormState, requestFormReset) to the virtual react-dom module source and
// returns the extra default-export members. It returns "" when the runtime
// package does not ship the compat additions.
func reactCompatDOMExtras(root string, contents *string) string {
	mod := resolver.NodeModule(root, "@krate/runtime/react-compat")
	if mod == "" {
		return ""
	}
	const names = "useFormStatus, useFormState, requestFormReset"
	*contents += "import * as __cns from \"preact/compat\";\nimport { options as __opts } from \"preact\";\n" +
		"import { createReactCompatExtras as __mk } from " + strconv.Quote(filepath.ToSlash(mod)) + ";\n" +
		"const __x = /* @__PURE__ */ __mk(__cns, __opts);\n" +
		"export const useFormStatus = __x.useFormStatus, useFormState = __x.useFormState, requestFormReset = __x.requestFormReset;\n"
	return ", " + names
}

// reactCompatPlugin gives `react` imports of Preact builds the React 19 APIs
// preact/compat lacks (useOptimistic, useActionState, use, cache, ...) next to
// everything it provides, on the same Preact instance. require() calls are
// left to the require plugins.
func reactCompatPlugin(root string) api.Plugin {
	return reactCompatPluginFor(root, false)
}

// reactServerCompatPlugin is reactCompatPlugin for a bundle that renders on
// the server. preact/compat's useSyncExternalStore ignores its third argument,
// so `useSyncExternalStore(subscribe, () => "EyeDropper" in window, () =>
// false)` threw "window is not defined" in a server render; React reads
// getServerSnapshot there, and so does this bundle's `react`.
func reactServerCompatPlugin(root string) api.Plugin {
	return reactCompatPluginFor(root, true)
}

// serverSyncExternalStore is the useSyncExternalStore of server bundles.
const serverSyncExternalStore = "import { useSyncExternalStore as __uses } from \"preact/compat\";\n" +
	"export function useSyncExternalStore(subscribe, getSnapshot, getServerSnapshot) { return __uses(subscribe, getServerSnapshot || getSnapshot); }\n"

func reactCompatPluginFor(root string, server bool) api.Plugin {
	ns := "krate-react-compat"
	if server {
		ns = "krate-react-compat-server"
	}
	return api.Plugin{
		Name: ns,
		Setup: func(pb api.PluginBuild) {
			// esbuild runs OnResolve callbacks concurrently: resolve once.
			modOnce := sync.OnceValue(func() string { return resolver.NodeModule(root, "@krate/runtime/react-compat") })
			// discreteOnce reports whether the runtime has installDiscreteEffects
			// (an older @krate/runtime does not).
			discreteOnce := sync.OnceValue(func() bool {
				mod := modOnce()
				if mod == "" || server {
					return false
				}
				data, err := os.ReadFile(mod)
				return err == nil && strings.Contains(string(data), "installDiscreteEffects")
			})
			pb.OnResolve(api.OnResolveOptions{Filter: `^react$`}, func(args api.OnResolveArgs) (api.OnResolveResult, error) {
				if args.Kind == api.ResolveJSRequireCall {
					return api.OnResolveResult{}, nil
				}
				mod := modOnce()
				// Only modules that name one of the additions take them: the
				// factory would otherwise ship, and look stateful, in every chunk.
				extras := mod != "" && mentions(args.Importer, reactExtraRe)
				if !extras && !server && !discreteOnce() {
					return api.OnResolveResult{}, nil
				}
				path := "react"
				if extras {
					path = "react+extras"
				}
				return api.OnResolveResult{Path: path, Namespace: ns}, nil
			})
			pb.OnLoad(api.OnLoadOptions{Filter: `.*`, Namespace: ns}, func(args api.OnLoadArgs) (api.OnLoadResult, error) {
				contents := "export * from \"preact/compat\";\nimport __compat from \"preact/compat\";\n"
				var members []string
				if discreteOnce() {
					// React 18's effect timing for discrete events (see
					// installDiscreteEffects in @krate/runtime/react-compat).
					contents += "import { options as __dopts } from \"preact\";\n" +
						"import { installDiscreteEffects as __ide } from " + strconv.Quote(filepath.ToSlash(modOnce())) + ";\n" +
						"__ide(__dopts);\n"
				}
				if args.Path == "react+extras" {
					contents += "import * as __cns from \"preact/compat\";\n" +
						"import { options as __opts } from \"preact\";\n" +
						"import { createReactCompatExtras as __mk } from " + strconv.Quote(filepath.ToSlash(modOnce())) + ";\n" +
						"const __x = /* @__PURE__ */ __mk(__cns, __opts);\n"
					for _, n := range reactCompatExtraNames {
						contents += "export const " + n + " = __x." + n + ";\n"
					}
					members = append(members, reactCompatExtraNames...)
				}
				if server {
					contents += serverSyncExternalStore
					members = append(members, "useSyncExternalStore")
				}
				contents += "export default { ...__compat, " + strings.Join(members, ", ") + " };\n"
				return api.OnLoadResult{Contents: &contents, Loader: api.LoaderJS, ResolveDir: root}, nil
			})
		},
	}
}

// routerHooksPlugin gives React-model bundles (Preact compat islands, client
// boundaries, real-React islands) value-returning router hooks. The hooks of
// @krate/runtime return getters for Krate-compiled components; a React-model
// component reads usePathname() as a string and useSearchParams() as a
// URLSearchParams, and must re-render when the URL changes. The bundle's own
// React supplies useSyncExternalStore. next/navigation, imported by a package
// written for Next.js, resolves to the same module.
func routerHooksPlugin(root string) api.Plugin {
	const ns = "krate-router-hooks"
	return api.Plugin{
		Name: ns,
		Setup: func(pb api.PluginBuild) {
			// esbuild runs OnResolve callbacks concurrently: resolve once.
			factoryOnce := sync.OnceValue(func() string { return resolver.NodeModule(root, "@krate/runtime/navigation-react") })
			pb.OnResolve(api.OnResolveOptions{Filter: `^@krate/runtime$`}, func(args api.OnResolveArgs) (api.OnResolveResult, error) {
				// The virtual module re-exports the real entry.
				if args.Namespace == ns || args.Kind == api.ResolveJSRequireCall {
					return api.OnResolveResult{}, nil
				}
				if factoryOnce() == "" {
					return api.OnResolveResult{}, nil
				}
				return api.OnResolveResult{Path: "@krate/runtime", Namespace: ns}, nil
			})
			// A package written for Next.js imports next/* itself (the migrator
			// rewrites only the project's imports). Next's hooks need its App
			// Router mounted and throw here; the runtime/boundary shims provide
			// the same surface.
			pb.OnResolve(api.OnResolveOptions{Filter: `^next/(navigation|link|image|head|router)(\.js)?$`}, func(args api.OnResolveArgs) (api.OnResolveResult, error) {
				if args.Kind == api.ResolveJSRequireCall || factoryOnce() == "" {
					return api.OnResolveResult{}, nil
				}
				p := strings.TrimSuffix(args.Path, ".js")
				return api.OnResolveResult{Path: p, Namespace: ns}, nil
			})
			pb.OnLoad(api.OnLoadOptions{Filter: `.*`, Namespace: ns}, func(args api.OnLoadArgs) (api.OnLoadResult, error) {
				if args.Path == "krate-boundary-tags" {
					contents := boundaryLinkShim
					return api.OnLoadResult{Contents: &contents, Loader: api.LoaderJS, ResolveDir: root}, nil
				}
				switch args.Path {
				case "next/navigation":
					contents := nextNavigationShim
					return api.OnLoadResult{Contents: &contents, Loader: api.LoaderJS, ResolveDir: root}, nil
				case "next/link":
					contents := `export { Link as default, Link } from "krate-boundary-tags";` + "\n"
					return api.OnLoadResult{Contents: &contents, Loader: api.LoaderJS, ResolveDir: root}, nil
				case "next/image":
					contents := `export { Image as default, Image } from "krate-boundary-tags";` + "\n"
					return api.OnLoadResult{Contents: &contents, Loader: api.LoaderJS, ResolveDir: root}, nil
				case "next/head":
					contents := `export { Head as default, Head } from "krate-boundary-tags";` + "\n"
					return api.OnLoadResult{Contents: &contents, Loader: api.LoaderJS, ResolveDir: root}, nil
				case "next/router":
					contents := nextRouterShim
					return api.OnLoadResult{Contents: &contents, Loader: api.LoaderJS, ResolveDir: root}, nil
				}
				names := []string{"usePathname", "useSearchParams", "useParams", "useRouter", "useSelectedLayoutSegment", "useSelectedLayoutSegments"}
				contents := "export * from \"@krate/runtime\";\n" +
					"import { useSyncExternalStore as __uses } from \"react\";\n" +
					"import { createValueNavigationHooks as __mk } from " + strconv.Quote(filepath.ToSlash(factoryOnce())) + ";\n" +
					"const __h = __mk(__uses);\n"
				for _, n := range names {
					contents += "export const " + n + " = __h." + n + ";\n"
				}
				// The runtime's own tags build DOM nodes, not Preact elements,
				// and need a document; Preact code gets the boundary versions.
				contents += "export { Head, Image, Link } from \"krate-boundary-tags\";\n"
				return api.OnLoadResult{Contents: &contents, Loader: api.LoaderJS, ResolveDir: root}, nil
			})
			// The shim below imports the value hooks through this name: a plain
			// "@krate/runtime" from inside the namespace is the real entry.
			pb.OnResolve(api.OnResolveOptions{Filter: `^krate-value-hooks$`}, func(api.OnResolveArgs) (api.OnResolveResult, error) {
				return api.OnResolveResult{Path: "@krate/runtime", Namespace: ns}, nil
			})
			pb.OnResolve(api.OnResolveOptions{Filter: `^krate-boundary-tags$`}, func(api.OnResolveArgs) (api.OnResolveResult, error) {
				return api.OnResolveResult{Path: "krate-boundary-tags", Namespace: ns}, nil
			})
		},
	}
}

// nextNavigationShim is next/navigation for a package in a React-model
// bundle: the runtime's hooks and navigation errors, plus the Next.js names
// the runtime has no use for, so a package importing them still builds.
const nextNavigationShim = `export { usePathname, useSearchParams, useParams, useRouter, useSelectedLayoutSegment, useSelectedLayoutSegments, redirect, permanentRedirect, notFound, forbidden, unauthorized } from "krate-value-hooks";
export const ReadonlyURLSearchParams = URLSearchParams;
export const RedirectType = { push: "push", replace: "replace" };
// Krate renders a page's head itself; styles a package collects this way are
// inserted by its own client code.
export function useServerInsertedHTML() {}
export function unstable_rethrow() {}
`

// nextRouterShim is next/router for a package in a React-model bundle.
const nextRouterShim = `import { usePathname, useSearchParams, useParams, useRouter as __useNavRouter } from "krate-value-hooks";
const __noopEvents = { on() {}, off() {}, emit() {} };
export function useRouter() {
  const r = __useNavRouter();
  const pathname = usePathname() || "/";
  const sp = useSearchParams();
  const params = useParams() || {};
  const query = { ...params };
  if (sp && typeof sp.forEach === "function") {
    sp.forEach((v, k) => { query[k] = v; });
  }
  const qs = sp && typeof sp.toString === "function" ? sp.toString() : "";
  const asPath = qs ? pathname + "?" + qs : pathname;
  return {
    pathname,
    route: pathname,
    asPath,
    query,
    isReady: true,
    isFallback: false,
    isPreview: false,
    basePath: "",
    locale: undefined,
    locales: undefined,
    defaultLocale: undefined,
    push: (u) => r.push(typeof u === "string" ? u : (u && u.pathname) || "/"),
    replace: (u) => r.replace(typeof u === "string" ? u : (u && u.pathname) || "/"),
    back: () => r.back(),
    reload: () => { if (typeof location !== "undefined") location.reload(); },
    prefetch: (u) => Promise.resolve(r.prefetch && r.prefetch(typeof u === "string" ? u : (u && u.pathname) || "/")),
    events: __noopEvents,
  };
}
const __defaultRouter = {
  events: __noopEvents,
  push: (u) => { if (typeof window !== "undefined" && window.krateRouter) return window.krateRouter.push(u); },
  replace: (u) => { if (typeof window !== "undefined" && window.krateRouter) return window.krateRouter.replace(u); },
  back: () => { if (typeof history !== "undefined") history.back(); },
  prefetch: () => Promise.resolve(),
};
export default __defaultRouter;
`

// islandRequirePlugin lets CommonJS code (swr's use-sync-external-store shim,
// older hook libraries) `require("react")`. The shared Preact modules are
// external ESM, which esbuild cannot require from an ES module bundle, so a
// require call resolves to a tiny module that re-exports the import.
func islandRequirePlugin() api.Plugin {
	return api.Plugin{
		Name: "krate-island-require",
		Setup: func(pb api.PluginBuild) {
			target := map[string]string{
				"react":                 "preact/compat",
				"react-dom":             "preact/compat",
				"react-dom/client":      "preact/compat",
				"preact/compat":         "preact/compat",
				"preact/hooks":          "preact/hooks",
				"preact":                "preact",
				"react/jsx-runtime":     "preact/jsx-runtime",
				"react/jsx-dev-runtime": "preact/jsx-runtime",
				"preact/jsx-runtime":    "preact/jsx-runtime",
			}
			pb.OnResolve(api.OnResolveOptions{Filter: `^(react|react-dom|react-dom/client|react/jsx-runtime|react/jsx-dev-runtime|preact|preact/compat|preact/hooks|preact/jsx-runtime)$`}, func(args api.OnResolveArgs) (api.OnResolveResult, error) {
				if args.Kind != api.ResolveJSRequireCall {
					return api.OnResolveResult{}, nil
				}
				return api.OnResolveResult{Path: target[args.Path], Namespace: "krate-island-require"}, nil
			})
			pb.OnLoad(api.OnLoadOptions{Filter: `.*`, Namespace: "krate-island-require"}, func(args api.OnLoadArgs) (api.OnLoadResult, error) {
				contents := fmt.Sprintf("export * from %q;\n", args.Path)
				if args.Path == "preact/compat" {
					contents += "import d from \"preact/compat\";\nexport default d;\n"
				}
				return api.OnLoadResult{Contents: &contents, Loader: api.LoaderJS}, nil
			})
		},
	}
}

func (b *Builder) buildIslandSSR(src, resolveDir string, sink *islandCSSSink, prov *islandProviders, nav string) (string, error) {
	out, err := b.buildIslandBundle(src, resolveDir, true, islandRenderToStringPlugin(resolveDir), sink, prov)
	if err != nil {
		return "", err
	}
	// The page the render is for: the router hooks have no location here.
	// It is set at run time, so the bundle stays shared by every page.
	if nav != "" {
		out = append([]byte(nav), out...)
	}
	if res, ok := b.workerScript("islands-ssr", string(out), islandSSRReads); ok {
		if res.Threw {
			return "", errors.New(res.Err)
		}
		if v := res.Reads[0]; v.Set && v.S != "" {
			return "", errors.New(v.S)
		}
		if v := res.Reads[1]; v.IsString {
			return markNavUnknown(v.S, res.Reads[2].Set && res.Reads[2].S == "true"), nil
		}
		return "", fmt.Errorf("island server render did not produce HTML")
	}
	defer b.timeQuickJS("islands-ssr")()
	rt, err := jsruntime.New()
	if err != nil {
		return "", err
	}
	defer rt.Close()
	if _, err := rt.Execute(string(out)); err != nil {
		return "", err
	}
	if v, err := rt.GetGlobal("__krate_island_ssr_error"); err == nil && v != nil && fmt.Sprint(v) != "" {
		return "", fmt.Errorf("%v", v)
	}
	v, err := rt.GetGlobal("__krate_island_html")
	if err != nil {
		return "", err
	}
	html, ok := v.(string)
	if !ok {
		return "", fmt.Errorf("island server render did not produce HTML")
	}
	unknown, _ := rt.GetGlobal("__KRATE_PRERENDER_NAV_UNKNOWN__")
	return markNavUnknown(html, unknown == true), nil
}

// islandRerenderMarker leads the server markup of an island whose router
// hooks did not know the page (a page rendered per request). The island then
// renders over the markup instead of hydrating it: Preact's hydrate keeps the
// server's attributes, so an active link class rendered for "/" would stay.
const islandRerenderMarker = `<template data-krate-rerender></template>`

func markNavUnknown(html string, unknown bool) string {
	if !unknown || html == "" {
		return html
	}
	return islandRerenderMarker + html
}

// islandPrerenderNav is the script that tells the router hooks of an island
// server render which page it renders (globalThis.__KRATE_PRERENDER__ in
// @krate/runtime's navigation), so usePathname() returns the page's path
// instead of "/". params fill a dynamic page's segments.
func islandPrerenderNav(page, pagesDir string, params map[string]string) string {
	dynamic := isDynamicRoute(page, pagesDir)
	if dynamic && params == nil {
		// Rendered per request, or a template without its params.
		return ""
	}
	path := routePathFor(page, pagesDir, params)
	if path == "" {
		return ""
	}
	nav := map[string]string{"pathname": path}
	if dynamic {
		nav["route"] = routeFromOutName(pageToOutput(page, pagesDir))
	}
	data, err := json.Marshal(nav)
	if err != nil {
		return ""
	}
	return "globalThis.__KRATE_PRERENDER__ = " + string(data) + ";\n"
}

// islandSSRReads read an island server render's error and markup, and
// whether its router hooks ran without the page's path.
var islandSSRReads = []string{"globalThis.__krate_island_ssr_error", "globalThis.__krate_island_html", "globalThis.__KRATE_PRERENDER_NAV_UNKNOWN__"}

func islandRenderToStringPlugin(resolveDir string) *api.Plugin {
	return &api.Plugin{
		Name: "krate-island-render-to-string",
		Setup: func(pb api.PluginBuild) {
			pb.OnResolve(api.OnResolveOptions{Filter: `^preact-render-to-string$`}, func(api.OnResolveArgs) (api.OnResolveResult, error) {
				return api.OnResolveResult{Path: "preact-render-to-string", Namespace: "krate-island-render"}, nil
			})
			pb.OnLoad(api.OnLoadOptions{Filter: `.*`, Namespace: "krate-island-render"}, func(api.OnLoadArgs) (api.OnLoadResult, error) {
				contents := islandRenderToStringJS
				return api.OnLoadResult{Contents: &contents, Loader: api.LoaderJS, ResolveDir: resolveDir}, nil
			})
		},
	}
}

// injectIslandSSR adds the server-rendered subtree to each island placeholder.
// It returns the page HTML and the <Head> content the islands rendered, which
// belongs in the document head.
// Head content repeated across islands (the same resource hint, the same
// <Head> tags) is kept once.
func injectIslandSSR(html string, rendered map[string]string) (string, string) {
	ids := make([]string, 0, len(rendered))
	for id := range rendered {
		ids = append(ids, id)
	}
	sort.Strings(ids)
	var head strings.Builder
	seen := map[string]bool{}
	for _, id := range ids {
		inner := rendered[id]
		if inner == "" {
			continue
		}
		inner, blocks := liftIslandHeadBlocks(inner)
		for _, h := range blocks {
			if !seen[h] {
				seen[h] = true
				head.WriteString(h)
			}
		}
		if inner == "" {
			// Only head content: the island has no server markup.
			continue
		}
		placeholder := `<div data-krate-island="` + id + `" style="display:contents"></div>`
		replacement := `<div data-krate-island="` + id + `" data-krate-island-ssr style="display:contents">` + inner + `</div>`
		html = strings.ReplaceAll(html, placeholder, replacement)
	}
	return html, head.String()
}

const (
	islandHeadOpen  = "<krate-head>"
	islandHeadClose = "</krate-head>"
)

// liftIslandHead removes the <krate-head> wrappers an island's <Head> renders
// from its server markup and returns them separately. Wrappers nest; the
// content of the outermost one is kept, inner wrappers are dropped.
func liftIslandHead(html string) (body, head string) {
	body, blocks := liftIslandHeadBlocks(html)
	return body, strings.Join(blocks, "")
}

// liftIslandHeadBlocks is liftIslandHead returning the content of each
// outermost wrapper separately.
func liftIslandHeadBlocks(html string) (body string, blocks []string) {
	if !strings.Contains(html, islandHeadOpen) {
		return html, nil
	}
	var out, hb strings.Builder
	i := 0
	for i < len(html) {
		open := strings.Index(html[i:], islandHeadOpen)
		if open < 0 {
			break
		}
		out.WriteString(html[i : i+open])
		j := i + open + len(islandHeadOpen)
		depth := 1
		for depth > 0 && j < len(html) {
			nextOpen := strings.Index(html[j:], islandHeadOpen)
			nextClose := strings.Index(html[j:], islandHeadClose)
			if nextClose < 0 {
				hb.WriteString(html[j:])
				j = len(html)
				break
			}
			if nextOpen >= 0 && nextOpen < nextClose {
				hb.WriteString(html[j : j+nextOpen])
				j += nextOpen + len(islandHeadOpen)
				depth++
				continue
			}
			hb.WriteString(html[j : j+nextClose])
			j += nextClose + len(islandHeadClose)
			depth--
		}
		if hb.Len() > 0 {
			blocks = append(blocks, hb.String())
			hb.Reset()
		}
		i = j
	}
	out.WriteString(html[min(i, len(html)):])
	return out.String(), blocks
}

// islandTagNames are the compiler-provided tags an island module may use as
// globals, the way a Krate component does.
var islandTagNames = []string{"Head", "Suspense", "Script", "Style", "Link", "Image", "Icon", "SyntaxHighlight"}

// injectIslandTags imports the tags a module uses and does not bind itself.
func injectIslandTags(src string) string { return injectIslandTagsFrom(src, "krate-island-tags") }

// injectIslandTagsFrom is injectIslandTags importing from another module.
func injectIslandTagsFrom(src, spec string) string {
	src, names := tagImports(src, islandTagNames)
	if len(names) == 0 {
		return src
	}
	return "import { " + strings.Join(names, ", ") + " } from \"" + spec + "\"; " + src
}

// tagImports returns the import specifiers for the tags a module uses and
// does not bind itself, and the module with its tags renamed to match.
//
// A tag is the compiler's only where its name is not bound: in
// `function Row({ icon: Icon }) { return <Icon /> }` it is the parameter, also
// when another component of the module renders the built-in <Icon>.
//
// A module that also reads one of the names as a global value (`new Image()`
// is the DOM constructor, as in any other module) gets the tag under an alias
// and its JSX tags rewritten to it: importing it under its own name would
// shadow the browser global.
func tagImports(src string, tags []string) (string, []string) {
	var names []string
	var edits []tagEdit
	var prog *ast.Program
	parsed := false
	for _, tag := range tags {
		if !strings.Contains(src, "<"+tag) || importsBinding(src, tag) {
			continue
		}
		declared := declaresBinding(src, tag)
		if !declared && !islandTagReadAsValue(src, tag) {
			names = append(names, tag)
			continue
		}
		// The name is also something else here: look at the scopes.
		if !parsed {
			parsed = true
			if p, errs := jsxsrc.Parse("module.tsx", src); len(errs) == 0 {
				prog = p
			}
		}
		if prog == nil {
			if !declared {
				src = islandTagRe(tag).ReplaceAllString(src, "<${1}"+islandTagAlias+tag+"${2}")
				names = append(names, tag+" as "+islandTagAlias+tag)
			}
			continue
		}
		els, read := inlineaction.TagUses(prog, tag)
		if len(els) == 0 {
			continue
		}
		if !read {
			names = append(names, tag)
			continue
		}
		names = append(names, tag+" as "+islandTagAlias+tag)
		for _, el := range els {
			edits = append(edits, tagEdit{el.Position.Offset, tag})
			if el.Closing != nil {
				edits = append(edits, tagEdit{el.Closing.Offset, tag})
			}
		}
	}
	sort.Slice(edits, func(i, j int) bool { return edits[i].at > edits[j].at })
	for _, e := range edits {
		at := e.at + strings.Index(src[e.at:], e.tag)
		src = src[:at] + islandTagAlias + src[at:]
	}
	return src, names
}

// tagEdit puts islandTagAlias before the name of the tag (opening or closing)
// that starts at the byte offset at.
type tagEdit struct {
	at  int
	tag string
}

const islandTagAlias = "__krateTag_"

// islandTagRe matches the opening and closing JSX tags of name.
func islandTagRe(name string) *regexp.Regexp {
	return regexp.MustCompile(`<(/?)` + regexp.QuoteMeta(name) + `([\s/>])`)
}

// islandTagReadAsValue reports whether src mentions name outside a JSX tag
// an import clause or a property access (a global read like `new Image()`).
func islandTagReadAsValue(src, name string) bool {
	rest := importClauseRe.ReplaceAllString(islandTagRe(name).ReplaceAllString(src, "<${2}"), "import from '")
	return regexp.MustCompile(`(^|[^.\w$])` + regexp.QuoteMeta(name) + `\b`).MatchString(rest)
}

// islandTagsPlugin serves the module injectIslandTags imports. On the server
// <Head> wraps its children in <krate-head>, which liftIslandHead moves into
// the document head; in the browser it renders nothing in place and applies
// its title and meta tags.
func islandTagsPlugin(root string) api.Plugin {
	const ns = "krate-island-tags"
	// Head, Image and Link are the boundary versions, which a client component's
	// server render module also uses (see boundaryLinkShim), so both renders
	// agree.
	contents := `import { h, Fragment } from "preact";
const none = () => null;
export { Head, Image, Link } from "krate-boundary-tags";
export const Script = none, Style = none, Icon = none;
export const Suspense = (p) => h(Fragment, null, p.children);
export const SyntaxHighlight = (p) => h("pre", null, h("code", null, p.children));
`
	return api.Plugin{
		Name: "krate-island-tags",
		Setup: func(pb api.PluginBuild) {
			pb.OnResolve(api.OnResolveOptions{Filter: `^krate-island-tags$`}, func(api.OnResolveArgs) (api.OnResolveResult, error) {
				return api.OnResolveResult{Path: "krate-island-tags", Namespace: ns}, nil
			})
			pb.OnResolve(api.OnResolveOptions{Filter: `^krate-boundary-tags$`, Namespace: ns}, func(api.OnResolveArgs) (api.OnResolveResult, error) {
				return api.OnResolveResult{Path: "krate-boundary-tags", Namespace: ns}, nil
			})
			pb.OnLoad(api.OnLoadOptions{Filter: `.*`, Namespace: ns}, func(args api.OnLoadArgs) (api.OnLoadResult, error) {
				if args.Path == "krate-boundary-tags" {
					shim := boundaryLinkShim
					return api.OnLoadResult{Contents: &shim, Loader: api.LoaderJS, ResolveDir: root}, nil
				}
				return api.OnLoadResult{Contents: &contents, Loader: api.LoaderJS, ResolveDir: root}, nil
			})
		},
	}
}

// preactEffectOrderJS makes the browser's Preact run passive effects in
// React's order. React flushes the useEffect callbacks of earlier commits
// before it renders again; Preact runs them after the next frame, and early
// only for a component that re-renders itself. A re-render that a layout
// effect starts (in the same pass) then runs a child's effects before a
// parent's from the commit before: Radix's Tooltip content subscribes to
// "tooltip.open" before the Tooltip announces its own opening, and closes at
// once. After each commit, the next component render first flushes the queue
// (Preact hands it to options.requestAnimationFrame). __c and __r are Preact's
// commit and render hooks, which preact/hooks itself uses.
//
// Only a commit that ends a render counts. A portal (compat's createPortal
// calls render() while its parent renders) commits in the middle of the outer
// render, and the queue then holds the effects of components rendered earlier
// in that pass, whose layout and insertion effects have not run: flushing them
// ran motion's useEffect before its useInsertionEffect handed it the new props,
// so an `animate` change never started (Genesis sidebar labels after a Radix
// tooltip). preactRenderTrackingJS keeps the vnodes being diffed in
// options.__krateOpen; a commit with none left ends a render.
const preactEffectOrderJS = preactRenderTrackingJS + `
var __pending = null, __committed = false;
var __raf = __o.requestAnimationFrame, __commit = __o.__c, __render = __o.__r;
function __afterFrame(cb) {
  if (__raf) return __raf(cb);
  var t, r;
  var done = function () { clearTimeout(t); if (r) cancelAnimationFrame(r); setTimeout(cb); };
  t = setTimeout(done, 35);
  if (typeof requestAnimationFrame == "function") r = requestAnimationFrame(done);
}
__o.requestAnimationFrame = function (flush) {
  __pending = flush;
  __afterFrame(function () { if (__pending === flush) __pending = null; flush(); });
};
__o.__c = function (vnode, queue) {
  if (__commit) __commit(vnode, queue);
  if (!__o.__krateOpen.size) __committed = true;
};
__o.__r = function (vnode) {
  if (__committed) {
    __committed = false;
    var flush = __pending;
    __pending = null;
    if (flush) flush();
  }
  if (__render) __render(vnode);
};`

// preactHydrateMarkJS makes the shared preact module's hydrate() count the
// calls in progress on options, so a hook can tell a render that adopts
// server HTML from a client render. Preact keeps that state in diff()
// arguments only. Island and client-boundary loaders, and compat's hydrate
// and hydrateRoot, all call this export.
//
// It also gives a root the useId() mask its island's server render used.
// Preact numbers useId() from 0 in every root (P0-0, P0-1, ...), so two
// islands on a page repeat each other's ids. A root whose container carries
// __krateIds (the island's id prefix) holds the mask [prefix, counter] on its
// root vnode instead, and every render into the same container, and every
// portal under it, continues the same counter. options.__ is Preact's root
// hook (_root) and __m the vnode's mask (_mask); preact/hooks uses both.
const preactHydrateMarkJS = `
import { hydrate as __krateHydrate, options as __krateOptions } from "preact";
export function hydrate(vnode, parent) {
  __krateOptions.__krateHydrating = (__krateOptions.__krateHydrating || 0) + 1;
  try { return __krateHydrate(vnode, parent); } finally { __krateOptions.__krateHydrating--; }
}
var __krateRootHook = __krateOptions.__;
__krateOptions.__ = function (vnode, parent) {
  if (__krateRootHook) __krateRootHook(vnode, parent);
  if (!vnode || typeof vnode != "object" || !parent || vnode.__m) return;
  var m = parent.__krateMask;
  if (!m && parent.__krateIds != null) m = parent.__krateMask = [parent.__krateIds, 0];
  if (m) vnode.__m = m;
};`

// preactSyncExternalStoreJS is useSyncExternalStore with React's hydration
// semantics. preact/compat's ignores getServerSnapshot, so a component that
// hydrated server HTML rendered with getServerSnapshot (see
// serverSyncExternalStore) read getSnapshot instead. Preact does not patch
// attributes or structure while hydrating, so the DOM kept the server's
// markup while the component's state held the client value, until something
// re-rendered it. React hydrates with getServerSnapshot, then checks
// getSnapshot() before paint and re-renders the components whose value
// differs. Here a component that first renders inside hydrate() reads
// getServerSnapshot; its first layout effect, which runs before compat's,
// ends that, so compat's own check reads getSnapshot() and re-renders it on
// a difference. Every other render reads getSnapshot as before.
const preactSyncExternalStoreJS = `
import { useRef as __krateRef, useLayoutEffect as __krateLayoutEffect } from "preact/hooks";
import { options as __krateUsesOptions } from "preact";
import { useSyncExternalStore as __krateUses } from "preact/compat";
export function useSyncExternalStore(subscribe, getSnapshot, getServerSnapshot) {
  var ref = __krateRef(null);
  if (ref.current === null) ref.current = { hydrating: typeof getServerSnapshot == "function" && __krateUsesOptions.__krateHydrating > 0 };
  var st = ref.current;
  __krateLayoutEffect(function () { st.hydrating = false; }, []);
  return __krateUses(subscribe, st.hydrating ? function () { return st.hydrating ? getServerSnapshot() : getSnapshot(); } : getSnapshot);
}
__compat.useSyncExternalStore = useSyncExternalStore;`

// preactRenderTrackingJS keeps, in options.__krateOpen, the vnodes whose diff
// has started and not finished (__b is Preact's diff hook; a vnode whose render
// throws gets __e, its error hook, instead of diffed). It is empty between
// renders and non-empty while a render, or a portal's render inside one, runs.
// installDiscreteEffects in @krate/runtime/react-compat installs the same.
const preactRenderTrackingJS = `
import { options as __o } from "preact";
if (!__o.__krateOpen) {
  var __open = (__o.__krateOpen = new Set());
  var __diff = __o.__b, __diffed = __o.diffed, __error = __o.__e;
  __o.__b = function (vnode) { __open.add(vnode); if (__diff) __diff(vnode); };
  __o.diffed = function (vnode) { __open.delete(vnode); if (__diffed) __diffed(vnode); };
  __o.__e = function (error, vnode) { __open.delete(vnode); return __error.apply(this, arguments); };
}`

// preactExternalsPlugin marks exactly the given specifiers external.
func preactExternalsPlugin(exts []string) api.Plugin {
	return api.Plugin{
		Name: "krate-preact-externals",
		Setup: func(pb api.PluginBuild) {
			pb.OnResolve(api.OnResolveOptions{Filter: exactSpecFilter(exts)}, func(args api.OnResolveArgs) (api.OnResolveResult, error) {
				for _, ext := range exts {
					if args.Path == ext {
						return api.OnResolveResult{Path: args.Path, External: true}, nil
					}
				}
				return api.OnResolveResult{}, nil
			})
		},
	}
}

// ensurePreactShared builds the shared Preact chunks once per build and records
// the import map. Each specifier is a standalone ESM module; cross-specifier
// imports stay bare and are resolved by the import map.
func (b *Builder) ensurePreactShared() (map[string]string, error) {
	b.islandMu.Lock()
	defer b.islandMu.Unlock()
	if b.preactChunks != nil {
		return b.preactChunks, nil
	}
	specs := []struct {
		name      string
		externals []string
	}{
		{"preact", nil},
		{"preact/hooks", []string{"preact"}},
		{"preact/jsx-runtime", []string{"preact"}},
		{"preact/compat", []string{"preact", "preact/hooks", "preact/jsx-runtime"}},
	}
	urls := make(map[string]string, len(specs))
	deps := islandModuleGraph{}
	for _, s := range specs {
		// esbuild's `External` matches a package and all of its subpaths, so
		// "preact" would also externalize "preact/compat" (leaving a
		// self-referential re-export). Resolve exact specifiers only.
		var plugins []api.Plugin
		if len(s.externals) > 0 {
			plugins = append(plugins, preactExternalsPlugin(s.externals))
		}
		contents := fmt.Sprintf("export * from %q;", s.name)
		if s.name == "preact" {
			contents += preactHydrateMarkJS
		}
		if s.name == "preact/hooks" {
			contents += preactEffectOrderJS
		}
		if s.name == "preact/compat" {
			// preact/compat re-exports preact/hooks, which is externalized here.
			// esbuild cannot enumerate an external module's exports, so the
			// generated chunk lacks static hook exports (e.g. useLayoutEffect)
			// and Radix's `import { useLayoutEffect } from "react"` fails.
			// Re-export the hooks explicitly.
			contents += `
export { useState, useEffect, useLayoutEffect, useRef, useMemo, useCallback, useReducer, useContext, useId, useDebugValue, useImperativeHandle } from "preact/hooks";
// A star export never carries the default export, but classic code does
// "import React from 'react'" (recharts, headlessui, many design systems).
import __compat from "preact/compat";
export default __compat;` + preactSyncExternalStoreJS
		}
		result := esbuildBuild(api.BuildOptions{
			Stdin: &api.StdinOptions{
				Contents:   contents,
				ResolveDir: b.Root,
				Sourcefile: "krate-preact-shared.ts",
				Loader:     api.LoaderTS,
			},
			Bundle:            true,
			Write:             false,
			MinifyWhitespace:  b.shouldMinifyJS(),
			MinifyIdentifiers: b.shouldMinifyJS(),
			MinifySyntax:      b.shouldMinifyJS(),
			Format:            api.FormatESModule,
			Platform:          api.PlatformBrowser,
			Target:            api.ES2020,
			Plugins:           plugins,
			Define:            b.clientEnvDefines(),
			LogLevel:          api.LogLevelSilent,
			Metafile:          true,
		})
		if len(result.Errors) > 0 || len(result.OutputFiles) == 0 {
			var detail []string
			for _, e := range result.Errors {
				detail = append(detail, e.Text)
			}
			return nil, fmt.Errorf("external React components require Preact, which is not installed in this project\n  hint: install it with `pnpm add preact` (or `npm install preact`)\n  detail: %s", strings.Join(detail, "; "))
		}
		out := result.OutputFiles[0].Contents
		name := "chunks/preact-" + strings.ReplaceAll(s.name, "/", "-") + "." + hashContent(out) + ".js"
		chunksDir := filepath.Join(b.Cfg.OutDir, "chunks")
		if err := os.MkdirAll(chunksDir, 0755); err != nil {
			return nil, err
		}
		if err := fsutil.WriteFileIfChanged(filepath.Join(b.Cfg.OutDir, name), out, 0644); err != nil {
			return nil, err
		}
		urls[s.name] = assetHref(b.Cfg.BaseURLPath(), name)
		// The stdin build has one output; its imports are the externals.
		outs, _ := metafileImports(result.Metafile)
		for _, d := range outs {
			deps["/"+name] = d
		}
	}
	data, err := json.Marshal(map[string]any{"imports": urls})
	if err != nil {
		return nil, err
	}
	b.preactChunks = urls
	b.preactChunkDeps = deps
	b.islandImportMap = string(data)
	return urls, nil
}

// islandImportMapHTML returns the import map script for pages containing
// islands (empty when none).
func (b *Builder) islandImportMapHTML() string {
	b.islandMu.Lock()
	defer b.islandMu.Unlock()
	if b.islandImportMap == "" {
		return ""
	}
	return `<script type="importmap">` + b.islandImportMap + `</script>` + "\n"
}

// installedPreactVersion reads the project's resolved preact version. It is
// diagnostic only: an older release still builds, but is called out because
// islands rely on compat behavior added in later 10.x releases.
func installedPreactVersion(root string) string {
	dir := findPreactDir(root)
	if dir == "" {
		return ""
	}
	data, err := os.ReadFile(filepath.Join(dir, "package.json"))
	if err != nil {
		return ""
	}
	var pkg struct {
		Version string `json:"version"`
	}
	if json.Unmarshal(data, &pkg) != nil {
		return ""
	}
	return pkg.Version
}

func versionLess(a, b string) bool {
	parse := func(s string) [3]int {
		var out [3]int
		s = strings.SplitN(s, "-", 2)[0]
		for i, part := range strings.SplitN(s, ".", 3) {
			if i >= 3 {
				break
			}
			n := 0
			for _, r := range part {
				if r < '0' || r > '9' {
					break
				}
				n = n*10 + int(r-'0')
			}
			out[i] = n
		}
		return out
	}
	av, bv := parse(a), parse(b)
	for i := 0; i < 3; i++ {
		if av[i] != bv[i] {
			return av[i] < bv[i]
		}
	}
	return false
}

// anyPreactIsland reports whether any island of the page runs on Preact.
func anyPreactIsland(exts []irtree.ExternalComponent) bool {
	for _, e := range exts {
		if !e.RealReact {
			return true
		}
	}
	return false
}

// markIslandCallSites names each island's call site on the root elements of
// its server markup (dev source locations, see jsxsrc).
func (b *Builder) markIslandCallSites(exts []irtree.ExternalComponent, ssrHTML map[string]string) {
	for _, e := range exts {
		html, ok := ssrHTML[e.ID]
		if !ok || html == "" || e.Line <= 0 {
			continue
		}
		rel, ok := jsxsrc.RelPath(b.Root, e.File)
		if !ok {
			continue
		}
		name := strings.Join(append([]string{e.Local}, e.Members...), ".")
		loc := jsxsrc.Location(rel, ast.Pos{Line: e.Line, Col: e.Col})
		ssrHTML[e.ID] = renderer.MarkCompRoots(html, jsxsrc.CompToken(name, loc))
	}
}

// islandSSRReason rewords the failure of an island's build-time render. A
// component that suspends makes Preact say to use its async renderer, which
// is not something a Krate author can do; say what to do in Krate instead.
func islandSSRReason(reason, hint string) (string, string) {
	if strings.Contains(reason, "renderToStringAsync") {
		return "a component suspended (it threw a Promise, as a data fetch or an SWR fallback with a Promise does)",
			"this page is prerendered, so the island cannot wait for data: render it per request (make the page async or export `dynamic = \"force-dynamic\"`), or keep the island client-only intentionally"
	}
	return reason, hint
}
