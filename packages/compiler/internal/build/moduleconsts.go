package build

import (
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
func mergeModuleConstants(entry *ast.Program, extra []annotator.ModuleSource) (map[string]string, map[string]ast.Expr, *irtree.ModuleRun) {
	consts := make(map[string]string)
	inits := make(map[string]ast.Expr)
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

	// Top-level statements of the imported modules that change their bindings
	// (the entry module's are run by the IR builder, which decides first).
	var runs []*irtree.ModuleRun
	for _, m := range extra {
		if !isExternalModulePath(m.Path) {
			runs = append(runs, irtree.RunModule(m.Program, inits))
		}
	}
	run := irtree.MergeModuleRuns(runs...)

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
					}
				}
				if e, ok := inits[n.Remote]; ok {
					if _, taken := inits[local]; overwrite || !taken {
						inits[local] = e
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
	return consts, inits, run
}

// isExternalModulePath reports whether a module is a compiled dependency under
// node_modules. Such packages are bundled into islands; their module constants
// must not leak into the page hydration scope. Workspace @krate packages are
// Krate source and remain eligible.
func isExternalModulePath(p string) bool {
	return resolver.IsCompiledDependency("/" + strings.TrimPrefix(filepath.ToSlash(p), "./"))
}

// applyModuleBindings fills the module-level binding options of the IR build:
// constants and classes, namespace-merged vars, the imported modules' top-level
// statements, and `import * as ns` objects.
func applyModuleBindings(opts *irtree.BuildOptions, entryPath string, entry *ast.Program, extra []annotator.ModuleSource) {
	opts.ModuleConsts, opts.ModuleConstInits, opts.ModuleRun = mergeModuleConstants(entry, extra)
	bindDefaultImports(opts.ModuleConsts, opts.ModuleConstInits, annotator.ResolverOf(extra), entryPath, entry, extra)
	declOnly := map[string]bool{}
	var stmts []ast.Stmt
	for i := len(extra) - 1; i >= 0; i-- {
		m := extra[i]
		if isExternalModulePath(m.Path) || m.Program == nil {
			continue
		}
		for k := range irtree.CollectModuleDeclOnly(m.Program) {
			declOnly[k] = true
		}
		stmts = append(stmts, irtree.CollectModuleStmts(m.Program)...)
	}
	if len(declOnly) > 0 {
		opts.ModuleDeclOnly = declOnly
	}
	opts.ModuleStmts = stmts
	opts.ModuleNamespaces = moduleNamespaces(annotator.ResolverOf(extra), entryPath, entry, extra)
}

// bindDefaultImports binds the local name of a default import of a project
// module (`import cfg from "./config"`) to the value the module exports as
// default: a reference to the exported binding (`export default settings`,
// so both names share one value), or the exported expression itself
// (`export default { step: 2 }`). Imports whose local name is already a
// module binding are left alone.
func bindDefaultImports(consts map[string]string, inits map[string]ast.Expr, res *bundler.ImportResolver, entryPath string, entry *ast.Program, extra []annotator.ModuleSource) {
	if consts == nil || inits == nil {
		return
	}
	byPath := map[string]*ast.Program{}
	for _, m := range extra {
		if m.Program != nil && !isExternalModulePath(m.Path) {
			byPath[filepath.Clean(m.Path)] = m.Program
		}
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
			target := byPath[filepath.Clean(res.Resolve(path, strings.Trim(imp.Source, "\"'")))]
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
				inits[imp.Default] = expr
				decl := &ast.VarStmt{Kind: ast.VarConst, Decls: []*ast.VarDecl{{Name: imp.Default, Init: expr}}}
				if c, _ := irtree.CollectModuleConstants(&ast.Program{Body: []ast.Stmt{decl}}); c[imp.Default] != "" {
					consts[imp.Default] = c[imp.Default]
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
func moduleNamespaces(res *bundler.ImportResolver, entryPath string, entry *ast.Program, extra []annotator.ModuleSource) map[string]map[string]string {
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
