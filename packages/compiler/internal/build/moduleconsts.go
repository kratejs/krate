package build

import (
	"crypto/sha256"
	"encoding/hex"
	"path/filepath"
	"strings"

	"github.com/kratejs/krate/packages/compiler/ast"
	"github.com/kratejs/krate/packages/compiler/internal/annotator"
	"github.com/kratejs/krate/packages/compiler/internal/bundler"
	"github.com/kratejs/krate/packages/compiler/internal/irtree"
	"github.com/kratejs/krate/packages/compiler/internal/resolver"
)

// mergeModuleConstants builds a module-constant map for the IR builder from the
// entry page and its imported modules. Imported modules are visited first and
// the entry module overwrites on name collisions, and every module's
// `export { local as remote }` aliases are added (covering re-export barrels).
// buildOnly names the bindings only a compiled dependency declares: they fold
// at build time, but the browser gets them from the bundled package, so the
// page script must never declare its own copy.
func mergeModuleConstants(entry *ast.Program, extra []annotator.ModuleSource) (consts map[string]string, inits map[string]ast.Expr, run *irtree.ModuleRun, buildOnly map[string]bool) {
	consts = make(map[string]string)
	inits = make(map[string]ast.Expr)
	add := func(prog *ast.Program, overwrite bool) {
		if prog == nil {
			return
		}
		c, in := irtree.CollectModuleConstants(prog)
		for k, v := range c {
			if _, ok := consts[k]; overwrite || !ok {
				consts[k] = v
			}
		}
		for k, v := range in {
			if _, ok := inits[k]; overwrite || !ok {
				inits[k] = v
			}
		}
		for _, stmt := range prog.Body {
			exp, ok := stmt.(*ast.ExportStmt)
			if !ok {
				continue
			}
			for _, n := range exp.Named {
				if n.Local == "" || n.Remote == "" {
					continue
				}
				if v, ok := c[n.Local]; ok {
					if _, taken := consts[n.Remote]; overwrite || !taken {
						consts[n.Remote] = v
					}
				} else if v, ok := consts[n.Local]; ok {
					if _, taken := consts[n.Remote]; overwrite || !taken {
						consts[n.Remote] = v
					}
				}
				if e, ok := in[n.Local]; ok {
					if _, taken := inits[n.Remote]; overwrite || !taken {
						inits[n.Remote] = e
					}
				} else if e, ok := inits[n.Local]; ok {
					if _, taken := inits[n.Remote]; overwrite || !taken {
						inits[n.Remote] = e
					}
				}
			}
		}
	}
	for _, m := range extra {
		if isExternalModulePath(m.Path) {
			continue
		}
		add(m.Program, false)
	}
	add(entry, true)
	// A package component the build renders (one its functions were merged
	// for) reads its own module's constants: `var isProduction =
	// process.env.NODE_ENV === "production"`, `var omit = (o, k) => ...`.
	// They come last, so a name the project binds is never shadowed by a
	// dependency's.
	own := make(map[string]bool, len(inits)+len(consts))
	for k := range consts {
		own[k] = true
	}
	for k := range inits {
		own[k] = true
	}
	for _, m := range extra {
		if isExternalModulePath(m.Path) {
			add(m.Program, false)
		}
	}
	buildOnly = map[string]bool{}
	for k := range consts {
		if !own[k] {
			buildOnly[k] = true
		}
	}
	for k := range inits {
		if !own[k] {
			buildOnly[k] = true
		}
	}

	// Top-level statements of the imported modules that change their bindings
	// (the entry module's are run by the IR builder, which decides first).
	var runs []*irtree.ModuleRun
	for _, m := range extra {
		if !isExternalModulePath(m.Path) {
			runs = append(runs, irtree.RunModule(m.Program, inits))
		}
	}
	run = irtree.MergeModuleRuns(runs...)

	// Import aliases (`import { upper as shout }`) bind the local name to the
	// exported constant's value: the entry's first, then those of the imported
	// modules (a component module that imports `{ Layer as KLayer }` uses
	// KLayer in the markup it renders).
	bindAliases := func(prog *ast.Program, overwrite bool) {
		if prog == nil {
			return
		}
		for _, stmt := range prog.Body {
			imp, ok := stmt.(*ast.ImportStmt)
			if !ok {
				continue
			}
			for _, n := range imp.Named {
				local := n.Local
				if local == "" {
					local = n.Remote
				}
				if local == n.Remote {
					continue
				}
				if v, ok := consts[n.Remote]; ok {
					if _, taken := consts[local]; overwrite || !taken {
						consts[local] = v
						buildOnly[local] = buildOnly[n.Remote]
					}
				}
				if e, ok := inits[n.Remote]; ok {
					if _, taken := inits[local]; overwrite || !taken {
						inits[local] = e
						buildOnly[local] = buildOnly[n.Remote]
					}
				}
			}
		}
	}
	bindAliases(entry, true)
	for _, m := range extra {
		if !isExternalModulePath(m.Path) {
			bindAliases(m.Program, false)
		}
	}
	for k, v := range buildOnly {
		if !v {
			delete(buildOnly, k)
		}
	}
	return consts, inits, run, buildOnly
}

// isExternalModulePath reports whether a module is a compiled dependency under
// node_modules. Such packages are bundled into islands; their module constants
// must not leak into the page hydration scope. Workspace @krate packages are
// Krate source and remain eligible, except their krate.vendor files.
func isExternalModulePath(p string) bool {
	return resolver.IsCompiledDependency(rootedModulePath(filepath.ToSlash(p)))
}

// rootedModulePath gives a relative slash path ("./node_modules/x") a leading
// slash so the "/node_modules/" match sees its first segment. An absolute
// path is kept as is: IsCompiledDependency reads the package.json of a
// krate.vendor package from it, and "/C:/..." is no path on Windows.
func rootedModulePath(slash string) string {
	if strings.HasPrefix(slash, "/") || isDriveAbsSlash(slash) {
		return slash
	}
	return "/" + strings.TrimPrefix(slash, "./")
}

// isDriveAbsSlash reports a slash path with a Windows drive ("C:/...").
func isDriveAbsSlash(p string) bool {
	return len(p) >= 3 && p[1] == ':' && p[2] == '/' &&
		(p[0] >= 'a' && p[0] <= 'z' || p[0] >= 'A' && p[0] <= 'Z')
}

// applyModuleBindings fills the module-level binding options of the IR build:
// constants and classes, namespace-merged vars, the imported modules' top-level
// statements, and `import * as ns` objects.
func applyModuleBindings(opts *irtree.BuildOptions, root, entryPath string, entry *ast.Program, extra []annotator.ModuleSource) {
	opts.ModuleConsts, opts.ModuleConstInits, opts.ModuleRun, opts.ModuleBuildOnly = mergeModuleConstants(entry, extra)
	bindDefaultImports(opts.ModuleConsts, opts.ModuleConstInits, annotator.ResolverOf(extra), root, entryPath, entry, extra)
	declOnly, lets := map[string]bool{}, map[string]bool{}
	var stmts []ast.Stmt
	for i := len(extra) - 1; i >= 0; i-- {
		m := extra[i]
		if isExternalModulePath(m.Path) || m.Program == nil {
			continue
		}
		for k := range irtree.CollectModuleDeclOnly(m.Program) {
			declOnly[k] = true
		}
		for k := range irtree.CollectModuleLets(m.Program) {
			lets[k] = true
		}
		stmts = append(stmts, irtree.CollectModuleStmts(m.Program)...)
	}
	if len(declOnly) > 0 {
		opts.ModuleDeclOnly = declOnly
	}
	if len(lets) > 0 {
		opts.ModuleLets = lets
	}
	opts.ModuleStmts = stmts
	opts.ModuleNamespaces = moduleNamespaces(annotator.ResolverOf(extra), root, entryPath, entry, extra)
}

// bindDefaultImports binds the local name of a default import of a project
// module (`import cfg from "./config"`) to the value the module exports as
// default: a reference to the exported binding (`export default settings`,
// so both names share one value), or the exported expression itself
// (`export default { step: 2 }`). Imports whose local name is already a
// module binding are left alone.
func bindDefaultImports(consts map[string]string, inits map[string]ast.Expr, res *bundler.ImportResolver, root, entryPath string, entry *ast.Program, extra []annotator.ModuleSource) {
	if consts == nil || inits == nil {
		return
	}
	byPath := map[string]*ast.Program{}
	for _, m := range extra {
		if m.Program != nil && !isExternalModulePath(m.Path) {
			byPath[filepath.Clean(m.Path)] = m.Program
		}
	}
	// One binding per exporting module holds a default-exported expression,
	// so every importer shares its single evaluation (`export default
	// createStore()` imported under two names is one store).
	hoisted := map[string]string{}
	hoist := func(target string, expr ast.Expr) string {
		if name, ok := hoisted[target]; ok {
			return name
		}
		// Named after the module's root-relative path, so the browser's
		// once-per-page module registry keeps one value per module across
		// client navigations.
		rel, err := filepath.Rel(root, target)
		if err != nil {
			rel = target
		}
		sum := sha256.Sum256([]byte(filepath.ToSlash(rel)))
		name := "__krate_default_" + hex.EncodeToString(sum[:4])
		hoisted[target] = name
		inits[name] = expr
		decl := &ast.VarStmt{Kind: ast.VarConst, Decls: []*ast.VarDecl{{Name: name, Init: expr}}}
		if c, _ := irtree.CollectModuleConstants(&ast.Program{Body: []ast.Stmt{decl}}); c[name] != "" {
			consts[name] = c[name]
		}
		return name
	}
	bind := func(path string, prog *ast.Program) {
		if prog == nil {
			return
		}
		for _, stmt := range prog.Body {
			imp, ok := stmt.(*ast.ImportStmt)
			if !ok || imp.Default == "" || imp.Source == "" {
				continue
			}
			if _, taken := inits[imp.Default]; taken {
				continue
			}
			targetPath := filepath.Clean(res.Resolve(path, strings.Trim(imp.Source, "\"'")))
			target := byPath[targetPath]
			if target == nil {
				continue
			}
			local, expr := defaultExportValue(target)
			switch {
			case local != "" && local != imp.Default:
				if _, ok := inits[local]; !ok {
					continue
				}
				inits[imp.Default] = &ast.Identifier{Name: local}
				if v, ok := consts[local]; ok {
					consts[imp.Default] = v
				}
			case expr != nil:
				name := hoist(targetPath, expr)
				inits[imp.Default] = &ast.Identifier{Name: name}
				if v, ok := consts[name]; ok {
					consts[imp.Default] = v
				}
			}
		}
	}
	bind(entryPath, entry)
	for _, m := range extra {
		if !isExternalModulePath(m.Path) {
			bind(m.Path, m.Program)
		}
	}
}

// defaultExportValue returns the binding a module exports as default, or the
// exported expression when the default export is not a binding. Functions and
// classes are bound as components and helpers elsewhere.
func defaultExportValue(prog *ast.Program) (string, ast.Expr) {
	for _, stmt := range prog.Body {
		exp, ok := stmt.(*ast.ExportStmt)
		if !ok {
			continue
		}
		if exp.Default {
			if exp.Local != "" {
				return exp.Local, nil
			}
			if es, ok := exp.Declaration.(*ast.ExprStmt); ok {
				switch es.Expression.(type) {
				case *ast.ArrowFn, *ast.ClassExpr:
					return "", nil
				}
				return "", es.Expression
			}
			return "", nil
		}
		for _, n := range exp.Named {
			if n.Remote == "default" && n.Local != "" && exp.ReexportSource == "" {
				return n.Local, nil
			}
		}
	}
	return "", nil
}

// moduleNamespaces maps each namespace-import binding (`import * as ns from`,
// `export * as ns from`) to the export names of the module it names.
func moduleNamespaces(res *bundler.ImportResolver, root, entryPath string, entry *ast.Program, extra []annotator.ModuleSource) map[string]map[string]string {
	byPath := map[string]*ast.Program{}
	for _, m := range extra {
		if m.Program != nil && !isExternalModulePath(m.Path) {
			byPath[filepath.Clean(m.Path)] = m.Program
		}
	}
	out := map[string]map[string]string{}
	visit := func(path string, prog *ast.Program) {
		if prog == nil {
			return
		}
		for _, stmt := range prog.Body {
			var ns, src string
			switch s := stmt.(type) {
			case *ast.ImportStmt:
				ns, src = s.Namespace, s.Source
				if ns == "" && src != "" && len(s.Named) > 0 {
					importedNamespaces(res, path, s, byPath, out)
				}
			case *ast.ExportStmt:
				ns, src = s.Namespace, s.ReexportSource
			}
			if ns == "" || src == "" {
				continue
			}
			target := res.Resolve(path, strings.Trim(src, "\"'"))
			tp := byPath[filepath.Clean(target)]
			if tp == nil {
				continue
			}
			if _, dup := out[ns]; dup {
				continue
			}
			out[ns] = exportBindings(res, filepath.Clean(target), byPath, map[string]bool{})
		}
	}
	visit(entryPath, entry)
	for _, m := range extra {
		if !isExternalModulePath(m.Path) {
			visit(m.Path, m.Program)
		}
	}
	if len(out) == 0 {
		return nil
	}
	return out
}

// importedNamespaces handles a named import of a namespace a module
// re-exports (`export * as motion from "./tags"` imported as
// `import { motion } from "pkg"`): the binding is that module's namespace
// object, so <motion.div> in client code resolves like `import * as`.
func importedNamespaces(res *bundler.ImportResolver, path string, imp *ast.ImportStmt, byPath map[string]*ast.Program, out map[string]map[string]string) {
	target := filepath.Clean(res.Resolve(path, strings.Trim(imp.Source, "\"'")))
	if byPath[target] == nil {
		return
	}
	for _, n := range imp.Named {
		local := n.Local
		if local == "" {
			local = n.Remote
		}
		if _, dup := out[local]; dup || n.Remote == "" || n.Remote == "default" {
			continue
		}
		if nsPath := namespaceReexport(res, target, n.Remote, byPath, map[string]bool{}); nsPath != "" {
			out[local] = exportBindings(res, nsPath, byPath, map[string]bool{})
		}
	}
}

// namespaceReexport returns the module whose namespace path exports as
// name (`export * as name from "..."`, also through `export *`), or "".
func namespaceReexport(res *bundler.ImportResolver, path, name string, byPath map[string]*ast.Program, seen map[string]bool) string {
	prog := byPath[path]
	if prog == nil || seen[path] {
		return ""
	}
	seen[path] = true
	for _, stmt := range prog.Body {
		exp, ok := stmt.(*ast.ExportStmt)
		if !ok || exp.ReexportSource == "" {
			continue
		}
		target := filepath.Clean(res.Resolve(path, strings.Trim(exp.ReexportSource, "\"'")))
		switch {
		case exp.Namespace == name:
			if byPath[target] != nil {
				return target
			}
		case exp.StarReexport && exp.Namespace == "":
			if found := namespaceReexport(res, target, name, byPath, seen); found != "" {
				return found
			}
		}
	}
	return ""
}

// exportBindings lists a module's exports as exported name -> flattened
// binding name, following `export *` through bundled modules.
func exportBindings(res *bundler.ImportResolver, path string, byPath map[string]*ast.Program, seen map[string]bool) map[string]string {
	out := map[string]string{}
	prog := byPath[path]
	if prog == nil || seen[path] {
		return out
	}
	seen[path] = true
	for _, stmt := range prog.Body {
		exp, ok := stmt.(*ast.ExportStmt)
		if !ok {
			continue
		}
		switch d := exp.Declaration.(type) {
		// The bundler may have moved an export to a private name
		// (bundler.OriginalName); `ns.member` still asks for the written one.
		case *ast.FnDecl:
			if !exp.Default && d.Name != "" {
				out[bundler.OriginalName(d.Name)] = d.Name
			}
		case *ast.ClassDecl:
			if !exp.Default && d.Name != "" {
				out[bundler.OriginalName(d.Name)] = d.Name
			}
		case *ast.VarStmt:
			for _, decl := range d.Decls {
				if decl != nil && decl.Name != "" {
					out[bundler.OriginalName(decl.Name)] = decl.Name
				}
			}
		}
		for _, n := range exp.Named {
			if n.Local != "" && n.Remote != "" && n.Remote != "default" {
				out[bundler.OriginalName(n.Remote)] = n.Local
			}
		}
		if exp.ReexportSource != "" {
			target := filepath.Clean(res.Resolve(path, strings.Trim(exp.ReexportSource, "\"'")))
			switch {
			case exp.StarReexport:
				for k, v := range exportBindings(res, target, byPath, seen) {
					if _, dup := out[k]; !dup {
						out[k] = v
					}
				}
			case exp.Namespace != "":
				out[exp.Namespace] = exp.Namespace
			default:
				for _, n := range exp.ReexportNamed {
					if n.Local != "" && n.Remote != "" && n.Remote != "default" {
						out[n.Remote] = n.Local
					}
				}
			}
		}
	}
	return out
}
