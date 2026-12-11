package build

import (
	"fmt"
	"path/filepath"
	"sort"
	"strconv"
	"strings"
	"sync"

	"github.com/kratejs/krate/packages/compiler/ast"
	"github.com/kratejs/krate/packages/compiler/internal/annotator"
	"github.com/kratejs/krate/packages/compiler/internal/bundler"
	"github.com/kratejs/krate/packages/compiler/internal/diag"
	"github.com/kratejs/krate/packages/compiler/internal/irtree"
	"github.com/kratejs/krate/packages/compiler/internal/resolver"
)

// import() chunks compiled by Krate.
//
// A project module that page code loads with import() is an ES module chunk
// under /chunks/. A module that has JSX or imports the runtime, itself or
// through the project modules it imports, is compiled like page code rather
// than bundled as is: its JSX is Krate's (reactive h() calls, a renderer
// component such as a @krate/three <Canvas> gets its children as a thunk),
// and the runtime it calls is the one the page loaded (the runtime's exports
// are page globals), so its signals, owners and mount() are the page's. The
// packages it imports are bundled into the chunk: a chunk that mounts a
// <Canvas> carries three.js and the engine, and the page script does not.
//
// A module with neither (a plain helper) keeps the plain bundle, which needs
// nothing from the page.

// chunkExport is one export of a chunk module: its name and the binding of
// the bundled program it names.
type chunkExport struct {
	Name  string
	Local string
}

// dynChunkBuild is the compiled form of one import() chunk in this build.
type dynChunkBuild struct {
	once     sync.Once
	js       string
	compiled bool // false: the module keeps the plain bundle
	packages bool // the chunk carries bundled npm packages
	err      error
}

// dynamicChunk compiles the import() chunk of the module at src once per
// build.
func (b *Builder) dynamicChunk(src string) *dynChunkBuild {
	v, _ := b.dynChunkBuilds.LoadOrStore(src, &dynChunkBuild{})
	c := v.(*dynChunkBuild)
	c.once.Do(func() { c.js, c.compiled, c.packages, c.err = b.krateChunkJS(src) })
	return c
}

// noteDynamicImports remembers the module behind each import() chunk URL
// (files maps source paths to URLs), so a chunk that ends up referenced but
// not written can be named (checkChunkRefs).
func (b *Builder) noteDynamicImports(files map[string]string) {
	for src, url := range files {
		b.dynImportSources.Store(url, src)
	}
}

// dynamicImportSource returns the module of an import() chunk URL (with the
// base path), or "".
func (b *Builder) dynamicImportSource(url string) string {
	rel := url
	if base := strings.TrimSuffix(b.Cfg.BaseURLPath(), "/"); base != "" {
		rel = strings.TrimPrefix(url, base)
	}
	if v, ok := b.dynImportSources.Load(rel); ok {
		return v.(string)
	}
	return ""
}

// dynamicChunkDeps returns the project files of the given import() chunks
// (keyed by source path): each chunk's module and the modules it imports.
func (b *Builder) dynamicChunkDeps(chunks map[string]string) []string {
	if len(chunks) == 0 {
		return nil
	}
	sources := make([]string, 0, len(chunks))
	for src := range chunks {
		sources = append(sources, src)
	}
	sort.Strings(sources)
	var out []string
	for _, src := range sources {
		bundle, err := b.newBundler().Bundle(src)
		if err != nil {
			out = append(out, src)
			continue
		}
		out = append(out, layoutDepPaths(src, bundle)...)
	}
	return out
}

// preloadableChunks drops from a page's chunk preloads the import() chunks
// that carry bundled packages. Such a chunk is what the page split off for
// its weight (a scene with three.js), so it is fetched when the import runs
// and not while the page loads. urls are relative to the base path.
func (b *Builder) preloadableChunks(urls []string) []string {
	if len(urls) == 0 {
		return urls
	}
	b.chunkMu.Lock()
	sources := make(map[string]string, len(b.chunks))
	for src, url := range b.chunks {
		sources[url] = src
	}
	b.chunkMu.Unlock()
	out := urls[:0:0]
	for _, u := range urls {
		if src, ok := sources[u]; ok {
			if c := b.dynamicChunk(src); c.err == nil && c.compiled && c.packages {
				continue
			}
		}
		out = append(out, u)
	}
	return out
}

// krateChunkJS compiles the module at src to an ES module the way page code
// is compiled. ok is false when the module needs nothing of that (see above)
// and the plain bundle should be written instead; packages reports bundled
// npm packages in the chunk.
func (b *Builder) krateChunkJS(src string) (js string, ok, packages bool, err error) {
	bundle, err := b.newBundler().Bundle(src)
	if err != nil {
		return "", false, false, err
	}
	entry := findEntryModule(bundle.Modules)
	if entry == nil || entry.Program == nil {
		return "", false, false, nil
	}
	if !chunkNeedsKrate(bundle) {
		return "", false, false, nil
	}
	fail := func(line, col int, msg, hint string) error {
		return diag.New(src, max(line, 1), max(col, 1), "import() chunk "+b.relPath(src)+": "+msg, hint, "").WithCode(diag.CodeChunkCompile)
	}

	exports, bad := chunkExports(entry.Program)
	if bad != nil {
		return "", false, false, fail(bad.pos.Line, bad.pos.Col, bad.msg, bad.hint)
	}
	if len(exports) == 0 {
		return "", false, false, fail(1, 1, "the module has no exports, so the code that imports it has nothing to call",
			"export the function the importing code calls, for example `export function show(el) { mount(() => <Scene />, el); }`")
	}

	ann := annotator.Annotate(entry.Program, b.Cfg, src, entry.SourceCode)
	extra := moduleSources(bundle, entry)
	annotator.MergeModuleFunctions(ann, extra)
	annotator.MergeImportAliases(ann, extra, annotator.ModuleSource{Program: entry.Program, Path: entry.Path, RawSource: entry.SourceCode, Resolver: bundle.Resolver})
	opts := b.irBuildOptions()
	// A chunk has no page to map back to.
	opts.SourcePositions = false
	applyModuleBindings(&opts, b.Root, entry.Path, entry.Program, extra)
	b.applyClientModuleStmts(&opts, bundle, entry)

	roots := make([]string, 0, len(exports))
	for _, e := range exports {
		roots = append(roots, e.Local)
	}
	rel := filepath.ToSlash(b.relPath(src))
	chunk := irtree.BuildModuleChunk(entry.Program, ann, opts, roots, "chunk:"+rel)
	if len(chunk.Errors) > 0 {
		return "", false, false, renderErrors(src, chunk.Errors)
	}
	if len(chunk.Missing) > 0 {
		names := make([]string, 0, len(chunk.Missing))
		for _, local := range chunk.Missing {
			for _, e := range exports {
				if e.Local == local {
					names = append(names, e.Name)
				}
			}
		}
		sort.Strings(names)
		return "", false, false, fail(1, 1, "cannot compile the export "+strings.Join(names, ", ")+": it is not a function or a top-level const, let or var of the module graph",
			"export functions, components, classes and top-level values declared in the project; a binding imported from a package cannot be re-exported from a module loaded with import()")
	}
	printTreeWarnings(b.stderr(), chunk.Warnings)

	var code strings.Builder
	for _, decl := range chunk.Decls {
		code.WriteString(decl)
		code.WriteString(";\n")
	}
	body := neutralizeClientEnv(code.String())

	// The packages the chunk's code calls are bundled into the chunk. The
	// shared vendor chunks are loaded per page, so a chunk any page may
	// import cannot count on them.
	used, err := usedVendorImports(collectVendorImports(bundle, b.Root), nil, nil, body)
	if err != nil {
		return "", false, false, err
	}
	var out strings.Builder
	if len(used) > 0 {
		vb, err := b.vendorBundleOf(used)
		if err != nil {
			return "", false, false, err
		}
		names := make([]string, len(used))
		for i, u := range used {
			names[i] = u.Local + "=__krateVendor[" + strconv.Quote(u.Local) + "]"
		}
		out.WriteString(vb.js + "\nvar " + strings.Join(names, ",") + ";\n")
	}
	out.WriteString(body)
	specs := make([]string, len(exports))
	for i, e := range exports {
		specs[i] = e.Local
		if e.Name != e.Local {
			specs[i] += " as " + e.Name
		}
	}
	out.WriteString("export { " + strings.Join(specs, ", ") + " };\n")

	result := out.String()
	if b.shouldMinifyJS() {
		result = minifyJS(result)
	}
	return strings.TrimSpace(result) + "\n", true, len(used) > 0, nil
}

// chunkNeedsKrate reports whether a chunk's project modules have JSX or
// import the runtime (or React, which compiles to it).
func chunkNeedsKrate(bundle *bundler.Bundle) bool {
	for _, m := range bundle.Modules {
		if m == nil || m.Program == nil || m.IsCSS || m.IsExternal || resolver.IsCompiledDependency(m.Path) {
			continue
		}
		for _, stmt := range m.Program.Body {
			if imp, isImport := stmt.(*ast.ImportStmt); isImport && runtimeSpecifier(strings.Trim(imp.Source, "\"'`")) {
				return true
			}
		}
		hasJSX := false
		irtree.WalkAST(m.Program, func(n any) bool {
			switch n.(type) {
			case *ast.JSXElement, *ast.JSXFragment:
				hasJSX = true
			}
			return !hasJSX
		})
		if hasJSX {
			return true
		}
	}
	return false
}

// chunkExportIssue is an export form a chunk cannot carry.
type chunkExportIssue struct {
	pos       ast.Pos
	msg, hint string
}

// chunkExports lists the exports of a chunk's entry module, in source order.
func chunkExports(prog *ast.Program) ([]chunkExport, *chunkExportIssue) {
	var out []chunkExport
	seen := map[string]bool{}
	add := func(name, local string) {
		if name == "" || local == "" || seen[name] {
			return
		}
		seen[name] = true
		out = append(out, chunkExport{Name: name, Local: local})
	}
	for _, stmt := range prog.Body {
		exp, ok := stmt.(*ast.ExportStmt)
		if !ok {
			continue
		}
		if exp.StarReexport || exp.Namespace != "" {
			return nil, &chunkExportIssue{exp.Position, "`export *` is not supported in a module loaded with import()",
				"name the exports: `export { show } from \"./scene\"`"}
		}
		declared := ""
		switch d := exp.Declaration.(type) {
		case *ast.FnDecl:
			declared = d.Name
		case *ast.ClassDecl:
			declared = d.Name
		case *ast.VarStmt:
			for _, v := range d.Decls {
				if v == nil {
					continue
				}
				add(v.Name, v.Name)
				for _, n := range v.Names {
					add(n, n)
				}
			}
		}
		if exp.Default {
			local := declared
			if local == "" {
				local = exp.Local
			}
			if local == "" {
				return nil, &chunkExportIssue{exp.Position, "the default export has no name",
					"declare it with a name: `export default function Scene() { ... }`"}
			}
			add("default", local)
		} else if declared != "" {
			add(declared, declared)
		}
		for _, list := range [][]ast.NamedExport{exp.Named, exp.ReexportNamed} {
			for _, n := range list {
				name := n.Remote
				if name == "" {
					name = n.Local
				}
				add(name, n.Local)
			}
		}
	}
	return out, nil
}

// dynamicChunkError wraps a failure to build one import() chunk so the build
// names the chunk and the reason.
func (b *Builder) dynamicChunkError(src, url string, err error) error {
	if d, ok := err.(diag.Diagnostic); ok && d.Code == diag.CodeChunkCompile {
		return d
	}
	return fmt.Errorf("import() chunk %s (%s): %w", b.relPath(src), url, err)
}
