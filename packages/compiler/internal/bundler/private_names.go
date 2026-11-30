package bundler

import (
	"crypto/sha256"
	"encoding/hex"
	"fmt"
	"os"
	"path/filepath"
	"reflect"
	"regexp"
	"sort"
	"strconv"
	"strings"
	"sync"

	"github.com/kratejs/krate/packages/compiler/ast"
	"github.com/kratejs/krate/packages/compiler/internal/diag"
	"github.com/kratejs/krate/packages/compiler/internal/resolver"
)

// Every module of a page ends up in one namespace: the component table, module
// constants and the hydration script are all keyed by name. Two modules with a
// private `function up()` would otherwise share whichever came last.
// isolatePrivateNames renames such a binding in all modules but the first. A
// default export can move too: importers ask for "the default", and one that
// binds it under the old name follows the rename. A name only changes when two
// modules really declare it (at the top or, for another module, inside a
// function: helpers are emitted next to the locals of the components that
// call them), so generated code stays readable.
//
// Named exports move too, by rewriting the modules that import them: the
// importing specifier asks for the new name, and the local binding follows when
// it had the old one. A named re-export (`export { x as y } from './m'`) keeps
// the public name and points at the new binding; an importer of such a barrel
// keeps asking for the public name and binds the new one locally. The same
// holds through `export *` and `export * as` barrels (a namespace keys its
// members by OriginalName). That is only safe when every consumer is visible
// as an import or a re-export of the module, so a module stays as it is, and
// the modules that export one name keep a warning (KR7116), when it is loaded
// with import(), is the entry, is a "use client" or "use server" module (or
// re-exported by one), whose consumers read export names from source, or
// exports the name under an alias. The entry's own top-level names claim
// theirs: another module's export of the page component's name moves. An
// ordinary import renames nothing: only a name that two modules declare is
// touched.

// PrivateNameMark separates a renamed binding from its module suffix.
const PrivateNameMark = "$m"

// OriginalName undoes the rename, for matching a binding against names written
// in config.
func OriginalName(name string) string {
	base, _, _ := strings.Cut(name, PrivateNameMark)
	return base
}

// moduleNames holds a module's top-level names.
type moduleNames struct {
	private map[string]bool // renameable: private bindings and the default export
	fixed   map[string]bool // named exports, which cannot move
}

func collectModuleNames(prog *ast.Program) moduleNames {
	n := moduleNames{private: map[string]bool{}, fixed: map[string]bool{}}
	for _, stmt := range prog.Body {
		exp, isExport := stmt.(*ast.ExportStmt)
		switch {
		case isExport && exp.Default:
			for _, name := range declaredNames(exp.Declaration) {
				n.private[name] = true
			}
		case isExport:
			n.fixed[exp.Local] = true
			for _, spec := range exp.Named {
				n.fixed[spec.Local] = true
			}
			for _, name := range declaredNames(exp.Declaration) {
				n.fixed[name] = true
			}
		default:
			for _, name := range declaredNames(stmt) {
				n.private[name] = true
			}
		}
	}
	delete(n.fixed, "")
	for name := range n.private {
		// esbuild helpers such as __publicField are the same in every file, so
		// sharing one copy is correct and smaller.
		if name == "" || n.fixed[name] || strings.HasPrefix(name, "__") {
			delete(n.private, name)
		}
	}
	return n
}

func (n moduleNames) declares(name string) bool { return n.private[name] || n.fixed[name] }

// importLocals calls fn with each name a module binds by importing, and the
// module the binding comes from ("" when it is not part of the bundle).
func (b *Bundler) importLocals(mod *Module, fn func(local, target string, isDefault bool)) {
	for _, stmt := range mod.Program.Body {
		imp, ok := stmt.(*ast.ImportStmt)
		if !ok {
			continue
		}
		target := b.resolveImportForModule(mod.Path, strings.Trim(imp.Source, "\"'`"))
		if imp.Default != "" {
			fn(imp.Default, target, true)
		}
		if imp.Namespace != "" {
			fn(imp.Namespace, "", false)
		}
		for _, spec := range imp.Named {
			local := spec.Local
			if local == "" {
				local = spec.Remote
			}
			fn(local, target, false)
		}
	}
}

func declaredNames(stmt ast.Stmt) []string {
	switch s := stmt.(type) {
	case *ast.FnDecl:
		return []string{s.Name}
	case *ast.ClassDecl:
		return []string{s.Name}
	case *ast.VarStmt:
		var names []string
		for _, d := range s.Decls {
			if d != nil {
				names = append(names, declBindingNames(d)...)
			}
		}
		return names
	}
	return nil
}

func (b *Bundler) isolatePrivateNames() {
	var mods []*Module
	for _, mod := range b.order {
		if mod.Program != nil && !mod.IsExternal {
			mods = append(mods, mod)
		}
	}
	if len(mods) < 2 {
		return
	}
	// The entry keeps its names, then modules in bundle order.
	sort.SliceStable(mods, func(i, j int) bool { return mods[i].IsEntry && !mods[j].IsEntry })

	// The planning below reads cached programs that another page's build may
	// be transforming in place (icons, images); hold them for reading until
	// the renames are applied, which take their own copies.
	unlock := b.readLockAll(mods)
	dynamic := b.dynamicImportTargets(mods)
	plan := b.planExportRenames(mods, dynamic)
	b.warnExportCollisions(mods, plan.shared)

	names := make(map[string]moduleNames, len(mods))
	used := map[string]bool{}
	for _, mod := range mods {
		n := collectModuleNames(mod.Program)
		for old, to := range plan.renames[mod.Path] {
			delete(n.fixed, old)
			n.fixed[to] = true
		}
		if ownsExports(mod) || dynamic[mod.Path] {
			for name := range n.private {
				n.fixed[name] = true
			}
			n.private = nil
		}
		names[mod.Path] = n
		for name := range n.fixed {
			used[name] = true
		}
	}
	// An import is a reference to the module that declares the name. Only one
	// that binds some other name, or a package, occupies it.
	for _, mod := range mods {
		b.importLocals(mod, func(local, target string, _ bool) {
			if n, ok := names[target]; !ok || !n.declares(local) {
				used[local] = true
			}
		})
	}

	// Helpers and module constants are emitted into the hydration scope of the
	// components that use them, next to the components' own locals, so a
	// private binding also moves when another module declares the name inside
	// a function (`const prefix = ...` in a component that calls a helper
	// reading the helper module's `prefix`).
	inner := map[string]map[string]bool{}
	for _, mod := range mods {
		top := map[string]bool{}
		for _, stmt := range mod.Program.Body {
			if exp, ok := stmt.(*ast.ExportStmt); ok {
				stmt = exp.Declaration
			}
			for _, name := range declaredNames(stmt) {
				top[name] = true
			}
		}
		for name := range renamableNames(mod.Program, func(name string) bool { return !top[name] }) {
			if inner[name] == nil {
				inner[name] = map[string]bool{}
			}
			inner[name][mod.Path] = true
		}
	}
	localElsewhere := func(name, path string) bool {
		for owner := range inner[name] {
			if owner != path {
				return true
			}
		}
		return false
	}

	renames := make(map[string]map[string]string, len(mods))
	for _, mod := range mods {
		n := names[mod.Path]
		for name := range n.private {
			if !mod.IsEntry && (used[name] || localElsewhere(name, mod.Path)) {
				if renames[mod.Path] == nil {
					renames[mod.Path] = map[string]string{}
				}
				renames[mod.Path][name] = name + b.privateSuffix(mod.Path)
			}
		}
		for name := range n.private {
			used[name] = true
		}
	}

	// A default import under the old name would now find another module's
	// binding, so it follows the rename.
	imports := map[string]map[string]string{}
	for _, mod := range mods {
		b.importLocals(mod, func(local, target string, isDefault bool) {
			if to, ok := renames[target][local]; ok && isDefault {
				if imports[mod.Path] == nil {
					imports[mod.Path] = map[string]string{}
				}
				imports[mod.Path][local] = to
			}
		})
	}
	// Importers of a renamed export ask for its new name.
	rewrites := plan.importerRewrites(b, mods)
	b.builtinImportRewrites(mods, rewrites, imports)
	unlock()
	for _, mod := range mods {
		if len(renames[mod.Path]) > 0 || len(imports[mod.Path]) > 0 || len(plan.renames[mod.Path]) > 0 || !rewrites[mod.Path].empty() {
			b.applyPrivateRenames(mod, renames[mod.Path], imports[mod.Path], plan.renames[mod.Path], rewrites[mod.Path])
		}
	}
}

// builtinImportRewrites renames the local binding of a component imported
// from a package under a built-in tag name (`import { Link } from "@acme/ui"`).
// renameReservedBindings does this for project imports, by specifier alone;
// a package import is renamed only when it resolves to a module of the bundle,
// so `import { Link } from "@krate/runtime"` stays the built-in.
func (b *Bundler) builtinImportRewrites(mods []*Module, rewrites map[string]moduleRewrites, imports map[string]map[string]string) {
	byPath := make(map[string]*Module, len(mods))
	for _, mod := range mods {
		byPath[mod.Path] = mod
	}
	bundled := func(target, name string) bool {
		origin, local := b.reexportOrigin(byPath, target, name, 0)
		mod := byPath[origin]
		if mod == nil || resolver.IsCompiledDependency(origin) {
			return false
		}
		if local == "default" {
			for _, stmt := range mod.Program.Body {
				if exp, ok := stmt.(*ast.ExportStmt); ok && exp.Default {
					return true
				}
			}
			return false
		}
		return exportsOwnName(mod.Program, local)
	}
	for _, mod := range mods {
		for _, stmt := range mod.Program.Body {
			imp, ok := stmt.(*ast.ImportStmt)
			if !ok {
				continue
			}
			src := strings.Trim(imp.Source, "\"'`")
			if isProjectSpecifier(src) {
				continue
			}
			target := b.resolveImportForModule(mod.Path, src)
			if imp.Default != "" && builtinComponentName(imp.Default) && bundled(target, "default") {
				if imports[mod.Path] == nil {
					imports[mod.Path] = map[string]string{}
				}
				if _, ok := imports[mod.Path][imp.Default]; !ok {
					imports[mod.Path][imp.Default] = imp.Default + reservedSuffix
				}
			}
			for _, spec := range imp.Named {
				local := spec.Local
				if local == "" {
					local = spec.Remote
				}
				if !builtinComponentName(local) || !bundled(target, spec.Remote) {
					continue
				}
				rw := rewrites[mod.Path]
				key := importKey{target, spec.Remote}
				if _, ok := rw.named[key]; ok {
					continue
				}
				if _, ok := rw.via[key]; ok {
					continue
				}
				if rw.via == nil {
					rw.via = map[importKey]string{}
				}
				rw.via[key] = local + reservedSuffix
				rewrites[mod.Path] = rw
			}
		}
	}
}

// readLockAll holds every distinct program of mods for reading and returns
// the release. The locks are taken in path order: two bundles that took them in
// their own module order could each hold one program and wait for the other's
// while writers queued on both, which blocks new readers.
func (b *Bundler) readLockAll(mods []*Module) func() {
	if b.readLock == nil {
		return func() {}
	}
	seen := map[*ast.Program]bool{}
	var progs []*Module
	for _, mod := range mods {
		if mod.Program == nil || seen[mod.Program] {
			continue
		}
		seen[mod.Program] = true
		progs = append(progs, mod)
	}
	sort.SliceStable(progs, func(i, j int) bool { return progs[i].Path < progs[j].Path })
	var unlocks []func()
	for _, mod := range progs {
		unlocks = append(unlocks, b.readLock(mod.Program))
	}
	return func() {
		for i := len(unlocks) - 1; i >= 0; i-- {
			unlocks[i]()
		}
	}
}

// importKey names one export of one module.
type importKey struct{ target, name string }

// exportPlan is the outcome of planning renames for exported names.
type exportPlan struct {
	// renames maps a module path to its exported bindings that move, and their
	// new names.
	renames map[string]map[string]string
	// shared lists names that stay shared between modules that cannot move.
	shared []exportClash
}

// exportClash is one name that several modules export and the bundle imports
// by that name.
type exportClash struct {
	name  string
	files []string
	// importers are the modules that import the name from one of files.
	importers []string
	// pkgOnly is set when a module involved is inside node_modules: the
	// build bundles a package apart from the project's modules, so its
	// export never meets a project module's, and the author cannot rename it.
	pkgOnly bool
}

// moduleRewrites are the import and re-export specifiers of one module that
// follow a renamed export.
type moduleRewrites struct {
	// named are named imports of the module that declares the renamed export:
	// the specifier asks for the new name.
	named map[importKey]string
	// via are named imports of a barrel that re-exports it: the specifier keeps
	// the public name and only the local binding changes.
	via map[importKey]string
	// reexports are `export { x } from` specifiers of the declaring module, by
	// the name they ask for.
	reexports map[importKey]string
}

func (r moduleRewrites) empty() bool {
	return len(r.named) == 0 && len(r.via) == 0 && len(r.reexports) == 0
}

// reexportOrigin follows named and `export *` re-exports from path to the
// module that declares name, and returns it with the name it has there.
func (b *Bundler) reexportOrigin(byPath map[string]*Module, path, name string, depth int) (string, string) {
	origin, local, _ := b.findReexportOrigin(byPath, path, name, depth)
	return origin, local
}

func (b *Bundler) findReexportOrigin(byPath map[string]*Module, path, name string, depth int) (string, string, bool) {
	mod := byPath[path]
	if mod == nil || depth > 16 {
		return path, name, false
	}
	for _, stmt := range mod.Program.Body {
		exp, ok := stmt.(*ast.ExportStmt)
		if !ok || exp.ReexportSource == "" || exp.StarReexport || exp.Namespace != "" {
			continue
		}
		for _, spec := range exp.ReexportNamed {
			if spec.Remote == name {
				origin, local, _ := b.findReexportOrigin(byPath, b.resolveImportForModule(path, strings.Trim(exp.ReexportSource, "\"'`")), spec.Local, depth+1)
				return origin, local, true
			}
		}
	}
	if name == "default" || exportsOwnName(mod.Program, name) {
		return path, name, true
	}
	// `export *` never re-exports the default.
	for _, stmt := range mod.Program.Body {
		exp, ok := stmt.(*ast.ExportStmt)
		if !ok || exp.ReexportSource == "" || !exp.StarReexport || exp.Namespace != "" {
			continue
		}
		target := b.resolveImportForModule(path, strings.Trim(exp.ReexportSource, "\"'`"))
		if origin, local, ok := b.findReexportOrigin(byPath, target, name, depth+1); ok {
			return origin, local, true
		}
	}
	return path, name, false
}

// exportsOwnName reports whether prog exports name from a binding of its own
// (a declaration or an `export { x as name }` list), not from a re-export.
func exportsOwnName(prog *ast.Program, name string) bool {
	if prog == nil {
		return false
	}
	for _, stmt := range prog.Body {
		exp, ok := stmt.(*ast.ExportStmt)
		if !ok || exp.Default || exp.ReexportSource != "" {
			continue
		}
		for _, n := range declaredNames(exp.Declaration) {
			if n == name {
				return true
			}
		}
		for _, spec := range exp.Named {
			if spec.Remote == name || (spec.Remote == "" && spec.Local == name) {
				return true
			}
		}
	}
	return false
}

// importerRewrites returns, per module, the specifiers that must follow a
// renamed export.
func (p exportPlan) importerRewrites(b *Bundler, mods []*Module) map[string]moduleRewrites {
	out := map[string]moduleRewrites{}
	if len(p.renames) == 0 {
		return out
	}
	byPath := make(map[string]*Module, len(mods))
	for _, mod := range mods {
		byPath[mod.Path] = mod
	}
	add := func(m map[importKey]string, k importKey, to string) map[importKey]string {
		if m == nil {
			m = map[importKey]string{}
		}
		m[k] = to
		return m
	}
	for _, mod := range mods {
		rw := out[mod.Path]
		for _, stmt := range mod.Program.Body {
			switch st := stmt.(type) {
			case *ast.ImportStmt:
				target := b.resolveImportForModule(mod.Path, strings.Trim(st.Source, "\"'`"))
				for _, spec := range st.Named {
					origin, name := b.reexportOrigin(byPath, target, spec.Remote, 0)
					to, ok := p.renames[origin][name]
					switch {
					case !ok:
					case origin == target:
						rw.named = add(rw.named, importKey{target, spec.Remote}, to)
					default:
						rw.via = add(rw.via, importKey{target, spec.Remote}, to)
					}
				}
			case *ast.ExportStmt:
				if st.ReexportSource == "" || st.StarReexport || st.Namespace != "" {
					continue
				}
				target := b.resolveImportForModule(mod.Path, strings.Trim(st.ReexportSource, "\"'`"))
				for _, spec := range st.ReexportNamed {
					if to, ok := p.renames[target][spec.Local]; ok {
						rw.reexports = add(rw.reexports, importKey{target, spec.Local}, to)
					}
				}
			}
		}
		if !rw.empty() {
			out[mod.Path] = rw
		}
	}
	return out
}

// planExportRenames decides which modules give up an exported name that the
// bundle imports from several modules. One module keeps the name (a module that
// cannot move, else the first); every other movable module gets a private one.
func (b *Bundler) planExportRenames(mods []*Module, dynamic map[string]bool) exportPlan {
	plan := exportPlan{renames: map[string]map[string]string{}}
	owners := map[string]map[string]bool{}
	// ownerMods lists each name's owners in mods order, so a clash group is
	// read off directly instead of scanning every module per name.
	ownerMods := map[string][]*Module{}
	aliased := map[string]map[string]bool{} // name -> modules exporting it as an alias
	for _, mod := range mods {
		// npm code (and krate.vendor files) is bundled for the browser by
		// esbuild under its own export names, never into the page namespace,
		// so its exports never move: an importer must keep asking for them.
		if resolver.IsCompiledDependency(mod.Path) {
			continue
		}
		// `import { X } from "./m"; export { X }` declares nothing: the
		// binding is m's, so this module does not own the name.
		importLocals := map[string]bool{}
		for _, stmt := range mod.Program.Body {
			if imp, ok := stmt.(*ast.ImportStmt); ok {
				for _, spec := range imp.Named {
					if spec.Local != "" {
						importLocals[spec.Local] = true
					} else {
						importLocals[spec.Remote] = true
					}
				}
				if imp.Default != "" {
					importLocals[imp.Default] = true
				}
				if imp.Namespace != "" {
					importLocals[imp.Namespace] = true
				}
			}
		}
		add := func(name string) {
			if owners[name] == nil {
				owners[name] = map[string]bool{}
			}
			if !owners[name][mod.Path] {
				ownerMods[name] = append(ownerMods[name], mod)
			}
			owners[name][mod.Path] = true
		}
		// The entry keeps every top-level name, so its private bindings (the
		// page component above all) claim the name against other modules'
		// exports: `export default function Table()` in a page must not meet
		// a package's `export function Table`.
		if mod.IsEntry {
			for _, stmt := range mod.Program.Body {
				if exp, ok := stmt.(*ast.ExportStmt); ok && exp.Default {
					stmt = exp.Declaration
				}
				for _, name := range declaredNames(stmt) {
					if name != "" && !strings.HasPrefix(name, "__") {
						add(name)
					}
				}
			}
		}
		for _, stmt := range mod.Program.Body {
			exp, ok := stmt.(*ast.ExportStmt)
			if !ok || exp.Default || exp.ReexportSource != "" {
				continue
			}
			for _, name := range declaredNames(exp.Declaration) {
				add(name)
			}
			for _, spec := range exp.Named {
				if spec.Local == spec.Remote {
					if !importLocals[spec.Local] {
						add(spec.Local)
					}
				} else if spec.Remote != "" && spec.Remote != "default" {
					// `export { remoteOnEvent as onEvent }` declares no onEvent,
					// but an importer's onEvent lands in the page scope, where it
					// meets another module's onEvent. The alias owner keeps the
					// name; a declaring owner moves.
					add(spec.Remote)
					if aliased[spec.Remote] == nil {
						aliased[spec.Remote] = map[string]bool{}
					}
					aliased[spec.Remote][mod.Path] = true
				}
			}
		}
	}

	imported := map[string]map[string]bool{}
	importers := map[string]map[string]bool{} // name -> display paths of importing modules
	pinned := map[string]bool{}               // modules whose consumers are not all rewritable
	var stars [][2]string                     // barrel -> target of each `export *`
	for _, mod := range mods {
		locals := map[string]string{} // import local -> target module
		for _, stmt := range mod.Program.Body {
			switch st := stmt.(type) {
			case *ast.ImportStmt:
				// A namespace import does not pin its module: the page builds
				// the namespace object from the export table, keyed by the
				// original names (build.exportBindings).
				target := b.resolveImportForModule(mod.Path, strings.Trim(st.Source, "\"'`"))
				for _, spec := range st.Named {
					if owners[spec.Remote][target] {
						if imported[spec.Remote] == nil {
							imported[spec.Remote] = map[string]bool{}
						}
						imported[spec.Remote][target] = true
						if importers[spec.Remote] == nil {
							importers[spec.Remote] = map[string]bool{}
						}
						importers[spec.Remote][b.displayPath(mod.Path)] = true
					}
					local := spec.Local
					if local == "" {
						local = spec.Remote
					}
					locals[local] = target
				}
				if st.Default != "" {
					locals[st.Default] = target
				}
			case *ast.ExportStmt:
				// Importers of a barrel are rewritten to follow a rename, through
				// `export *` and `export * as` as well (the namespace object and
				// member tags key by bundler.OriginalName). A barrel whose
				// consumers read export names from source keeps them as written.
				if st.ReexportSource != "" && (st.StarReexport || st.Namespace != "") {
					stars = append(stars, [2]string{mod.Path, b.resolveImportForModule(mod.Path, strings.Trim(st.ReexportSource, "\"'`"))})
				}
			}
		}
		// `import { X } from "./m"; export { X }` is a barrel as well.
		for _, stmt := range mod.Program.Body {
			if exp, ok := stmt.(*ast.ExportStmt); ok && exp.ReexportSource == "" {
				for _, spec := range exp.Named {
					if target, ok := locals[spec.Local]; ok {
						pinned[target] = true
					}
				}
			}
		}
	}

	byPath := make(map[string]*Module, len(mods))
	for _, mod := range mods {
		byPath[mod.Path] = mod
	}
	for changed := true; changed; {
		changed = false
		for _, e := range stars {
			barrel := byPath[e[0]]
			if pinned[e[1]] || barrel == nil {
				continue
			}
			if barrel.IsEntry || pinned[e[0]] || dynamic[e[0]] || ownsExports(barrel) {
				pinned[e[1]] = true
				changed = true
			}
		}
	}
	// A package module moves like a project one: its renamed copy is private to
	// this bundle, and every consumer of its exports is a visible import here.
	movable := func(mod *Module) bool {
		return !mod.IsEntry && !pinned[mod.Path] && !dynamic[mod.Path] && !ownsExports(mod)
	}

	// Two modules that both export a name collide in the page's namespace
	// whether or not the page imports it from both: a module calling its own
	// export would otherwise find the other module's declaration.
	clashNames := make([]string, 0, len(owners))
	for name, from := range owners {
		if len(from) > 1 {
			clashNames = append(clashNames, name)
		}
	}
	sort.Strings(clashNames)
	uniquePaths := len(byPath) == len(mods)
	for _, name := range clashNames {
		group := ownerMods[name]
		if !uniquePaths {
			group = nil
			for _, mod := range mods {
				if owners[name][mod.Path] {
					group = append(group, mod)
				}
			}
		}
		// An alias export cannot move (its binding has another name), so it
		// stays where it is like a module that cannot move.
		canMove := func(mod *Module) bool { return movable(mod) && !aliased[name][mod.Path] }
		keeper := group[0]
		for _, mod := range group {
			if !canMove(mod) {
				keeper = mod
				break
			}
		}
		stuck := []*Module{keeper}
		for _, mod := range group {
			if mod == keeper {
				continue
			}
			if !canMove(mod) {
				stuck = append(stuck, mod)
				continue
			}
			if plan.renames[mod.Path] == nil {
				plan.renames[mod.Path] = map[string]string{}
			}
			plan.renames[mod.Path][name] = name + b.privateSuffix(mod.Path)
		}
		if len(stuck) > 1 && len(imported[name]) > 1 && distinctFiles(stuck) > 1 {
			if os.Getenv("KRATE_DEBUG") == "exportclash" {
				for _, m := range stuck {
					fmt.Fprintf(os.Stderr, "exportclash %s: stuck %q (real %q)\n", name, m.Path, realPathOf(m.Path))
				}
				for t := range imported[name] {
					fmt.Fprintf(os.Stderr, "exportclash %s: imported %q\n", name, t)
				}
			}
			var files []string
			for _, mod := range stuck {
				files = append(files, b.displayPath(mod.Path))
			}
			sort.Strings(files)
			pkgOnly := false
			for _, mod := range stuck {
				if inNodeModules(mod.Path) {
					pkgOnly = true
				}
			}
			var by []string
			for f := range importers[name] {
				by = append(by, f)
			}
			sort.Strings(by)
			plan.shared = append(plan.shared, exportClash{name: name, files: files, importers: by, pkgOnly: pkgOnly})
		}
	}
	return plan
}

// distinctFiles counts the files behind mods. A workspace package reached
// through its real path and through a symlink is two modules but one file, so
// its exports do not clash with themselves. The same package reached from two
// checkouts (a project copy whose node_modules links point back into the
// original) is two files with one name and identical source: whichever one the
// page keeps behaves the same, so they count once as well.
func distinctFiles(mods []*Module) int {
	byReal := map[string]string{} // real path -> content key of its first module
	files := map[string]bool{}
	for _, mod := range mods {
		real := realPathOf(mod.Path)
		key, ok := byReal[real]
		if !ok {
			key = filepath.Base(mod.Path) + "\x00" + hashSource(mod.SourceCode)
			byReal[real] = key
		}
		files[key] = true
	}
	return len(files)
}

func hashSource(src string) string {
	sum := sha256.Sum256([]byte(src))
	return hex.EncodeToString(sum[:])
}

// displayPath is p relative to the project root, or p itself when it lies
// outside it, so a clash names the files apart.
func (b *Bundler) displayPath(p string) string {
	if rel, err := filepath.Rel(b.root, p); err == nil && rel != ".." && !strings.HasPrefix(rel, ".."+string(filepath.Separator)) {
		return filepath.ToSlash(rel)
	}
	return filepath.ToSlash(p)
}

// realPaths memoizes realPathOf for a build (cleared by ResetResolveCache).
var realPaths sync.Map

// realPathOf is p with its symlinks resolved, or p when that fails.
func realPathOf(p string) string {
	if v, ok := realPaths.Load(p); ok {
		return v.(string)
	}
	real := p
	if r, err := filepath.EvalSymlinks(p); err == nil {
		real = r
	}
	realPaths.Store(p, real)
	return real
}

func inNodeModules(path string) bool {
	return strings.Contains(filepath.ToSlash(path), "/node_modules/")
}

var dynamicImportRe = regexp.MustCompile("\\bimport\\(\\s*['\"`]([^'\"`]+)['\"`]\\s*\\)")

// dynamicImportTargets returns the modules loaded with import(). lazy() finds
// its component by the target's default export name.
func (b *Bundler) dynamicImportTargets(mods []*Module) map[string]bool {
	out := map[string]bool{}
	for _, mod := range mods {
		if !strings.Contains(mod.SourceCode, "import(") {
			continue
		}
		for _, m := range dynamicImportRe.FindAllStringSubmatch(mod.SourceCode, -1) {
			out[b.resolveImportForModule(mod.Path, m[1])] = true
		}
	}
	return out
}

func ownsExports(mod *Module) bool {
	if HasUseClientDirective(mod.SourceCode) {
		return true
	}
	_, isAction := isUseServerDirective(mod.Program.Body)
	return isAction
}

// warnExportCollisions reports a name that several modules export, that cannot
// be renamed, and that the bundle imports from more than one of them, on the
// entry module so it reaches the page's warnings. A clash is reported once per
// build, whichever page bundles it first: the shared cache remembers which ones
// were, keyed on the name and the exporting modules (the importers differ by page).
func (b *Bundler) warnExportCollisions(mods []*Module, clashes []exportClash) {
	var entry *Module
	for _, mod := range mods {
		if mod.IsEntry {
			entry = mod
		}
	}
	if entry == nil {
		return
	}
	for _, c := range clashes {
		if c.pkgOnly {
			continue
		}
		if b.cache != nil && !b.cache.firstWarning(c.name+"|"+strings.Join(c.files, ",")) {
			continue
		}
		d := diag.Diagnostic{
			File: entry.Path, Line: 1, Col: 1,
			Message: strings.Join(c.files, " and ") + " both export " + strconv.Quote(c.name) + " and cannot be renamed, so " + strings.Join(c.importers, ", ") + " may read the wrong one",
			Hint:    "modules on a page share one namespace, so both imports resolve to the same declaration; rename one of the exports",
		}
		d.Code, d.Severity = diag.CodeExportCollision, diag.SeverityWarning
		entry.Diagnostics = append(entry.Diagnostics, d)
	}
}

// applyPrivateRenames renames bindings and default imports in mod. exports are
// the module's own exported bindings that move (the export name follows), and
// named are the named imports that ask for a renamed export. Cached programs are
// shared between pages, so this happens on a copy, and the copy is kept for the
// next page that needs the same edits. A module the renames do not change keeps
// its program.
func (b *Bundler) applyPrivateRenames(mod *Module, bindings, imports, exports map[string]string, rw moduleRewrites) {
	orig := mod.Program
	shared := !mod.IsEntry && !mod.Rewritable
	// Another page's build may be transforming the cached program in place
	// (icons, images) while the edits are planned and the copy is taken.
	unlock := func() {}
	if shared && b.readLock != nil {
		unlock = b.readLock(orig)
	}
	edits := b.planPrivateRenames(mod.Path, orig, bindings, imports, exports, rw)
	if edits.empty() {
		unlock()
		return
	}
	var key string
	if shared {
		key = edits.key()
		if prog := b.cache.getRenamed(mod.Path, orig, key); prog != nil {
			unlock()
			mod.Program = prog
			return
		}
		mod.Program = cloneProgram(orig)
	}
	unlock()
	edits.apply(mod.Program)
	if shared {
		b.cache.putRenamed(mod.Path, orig, key, mod.Program)
	}
}

// renameEdits are the changes applyPrivateRenames makes to one program. The
// statements and specifiers are named by index, so the edits apply to a copy.
type renameEdits struct {
	// all renames bindings and their references.
	all map[string]string
	// defaults are import statements whose default binding is renamed.
	defaults []stmtEdit
	// exports are `export { a as b }` specifiers whose names change.
	exports []specEdit
	// specs are named import specifiers that ask for a renamed export.
	specs []specEdit
}

type stmtEdit struct {
	stmt int
	to   string
}

type specEdit struct {
	stmt, spec    int
	local, remote string
}

func (e *renameEdits) empty() bool {
	return len(e.all) == 0 && len(e.defaults) == 0 && len(e.exports) == 0 && len(e.specs) == 0
}

// key names the edits: two pages that make the same edits share one copy.
func (e *renameEdits) key() string {
	var sb strings.Builder
	keys := make([]string, 0, len(e.all))
	for k := range e.all {
		keys = append(keys, k)
	}
	sort.Strings(keys)
	for _, k := range keys {
		sb.WriteString(k)
		sb.WriteByte('=')
		sb.WriteString(e.all[k])
		sb.WriteByte(',')
	}
	sb.WriteByte('|')
	for _, d := range e.defaults {
		fmt.Fprintf(&sb, "%d=%s,", d.stmt, d.to)
	}
	for _, list := range [][]specEdit{e.exports, e.specs} {
		sb.WriteByte('|')
		for _, x := range list {
			fmt.Fprintf(&sb, "%d.%d=%s/%s,", x.stmt, x.spec, x.local, x.remote)
		}
	}
	return sb.String()
}

// planPrivateRenames works out the edits of applyPrivateRenames on prog
// without changing it.
func (b *Bundler) planPrivateRenames(path string, prog *ast.Program, bindings, imports, exports map[string]string, rw moduleRewrites) *renameEdits {
	all := make(map[string]string, len(bindings)+len(imports)+len(exports))
	for name := range renamableNames(prog, func(n string) bool { _, ok := bindings[n]; return ok }) {
		all[name] = bindings[name]
	}
	for name := range renamableNames(prog, func(n string) bool { _, ok := exports[n]; return ok }) {
		all[name] = exports[name]
	}
	for from, to := range imports {
		all[from] = to
	}
	e := &renameEdits{all: all}
	// A named import whose local binding is the old name follows the new one.
	for si, stmt := range prog.Body {
		imp, ok := stmt.(*ast.ImportStmt)
		if !ok || len(imp.Named) == 0 {
			continue
		}
		target := b.resolveImportForModule(path, strings.Trim(imp.Source, "\"'`"))
		for i := range imp.Named {
			spec := &imp.Named[i]
			to, ok := rw.named[importKey{target, spec.Remote}]
			viaBarrel := false
			if !ok {
				if to, ok = rw.via[importKey{target, spec.Remote}]; !ok {
					continue
				}
				viaBarrel = true
			}
			local := spec.Local
			if local == "" {
				local = spec.Remote
			}
			edit := specEdit{stmt: si, spec: i, local: spec.Local, remote: to}
			switch {
			case viaBarrel:
				// The barrel keeps the public name, so only the local moves.
				edit.local, edit.remote = to, spec.Remote
			case local == spec.Remote:
				edit.local = to
			}
			e.specs = append(e.specs, edit)
			// Through a barrel the binding takes the new name even when it
			// was an alias: the barrel's public name no longer leads to the
			// declaration once it moved, so the local must name it directly.
			if local == spec.Remote || viaBarrel {
				all[local] = to
			}
		}
	}
	for si, stmt := range prog.Body {
		switch st := stmt.(type) {
		case *ast.ImportStmt:
			if to, ok := imports[st.Default]; ok {
				e.defaults = append(e.defaults, stmtEdit{stmt: si, to: to})
			}
		case *ast.ExportStmt:
			if st.ReexportSource != "" {
				continue
			}
			// applyRenames leaves export lists alone: `export { Card }` names
			// the new binding and, like a declaration, the new export name.
			for i, spec := range st.Named {
				if to, ok := exports[spec.Local]; ok {
					remote := spec.Remote
					if spec.Remote == spec.Local {
						remote = to
					}
					e.exports = append(e.exports, specEdit{stmt: si, spec: i, local: to, remote: remote})
				}
			}
		}
	}
	return e
}

// apply makes the edits on prog, the program they were planned on or a copy.
func (e *renameEdits) apply(prog *ast.Program) {
	applyRenames(prog, e.all)
	for _, d := range e.defaults {
		prog.Body[d.stmt].(*ast.ImportStmt).Default = d.to
	}
	for _, x := range e.exports {
		spec := &prog.Body[x.stmt].(*ast.ExportStmt).Named[x.spec]
		spec.Local, spec.Remote = x.local, x.remote
	}
	for _, x := range e.specs {
		spec := &prog.Body[x.stmt].(*ast.ImportStmt).Named[x.spec]
		spec.Local, spec.Remote = x.local, x.remote
	}
}

// privateSuffix depends on the path within the project, so builds are
// reproducible across machines.
func (b *Bundler) privateSuffix(path string) string {
	rel := path
	if b.root != "" {
		if r, err := filepath.Rel(b.root, path); err == nil {
			rel = r
		}
	}
	sum := sha256.Sum256([]byte(filepath.ToSlash(rel)))
	return PrivateNameMark + hex.EncodeToString(sum[:3])
}

// cloneProgram deep-copies an AST.
func cloneProgram(prog *ast.Program) *ast.Program {
	out := reflect.New(reflect.TypeOf(prog).Elem())
	cloneValue(out.Elem(), reflect.ValueOf(prog).Elem(), map[uintptr]reflect.Value{})
	return out.Interface().(*ast.Program)
}

func cloneValue(dst, src reflect.Value, seen map[uintptr]reflect.Value) {
	switch src.Kind() {
	case reflect.Ptr:
		if src.IsNil() {
			return
		}
		if prev, ok := seen[src.Pointer()]; ok {
			dst.Set(prev)
			return
		}
		next := reflect.New(src.Type().Elem())
		seen[src.Pointer()] = next
		cloneValue(next.Elem(), src.Elem(), seen)
		dst.Set(next)
	case reflect.Interface:
		if src.IsNil() {
			return
		}
		next := reflect.New(src.Elem().Type()).Elem()
		cloneValue(next, src.Elem(), seen)
		dst.Set(next)
	case reflect.Struct:
		dst.Set(src)
		for i := 0; i < src.NumField(); i++ {
			if dst.Field(i).CanSet() {
				cloneValue(dst.Field(i), src.Field(i), seen)
			}
		}
	case reflect.Slice:
		if src.IsNil() {
			return
		}
		dst.Set(reflect.MakeSlice(src.Type(), src.Len(), src.Len()))
		for i := 0; i < src.Len(); i++ {
			cloneValue(dst.Index(i), src.Index(i), seen)
		}
	case reflect.Map:
		if src.IsNil() {
			return
		}
		dst.Set(reflect.MakeMapWithSize(src.Type(), src.Len()))
		for _, k := range src.MapKeys() {
			v := reflect.New(src.Type().Elem()).Elem()
			cloneValue(v, src.MapIndex(k), seen)
			dst.SetMapIndex(k, v)
		}
	default:
		dst.Set(src)
	}
}
