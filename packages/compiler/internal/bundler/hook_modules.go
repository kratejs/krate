package bundler

import (
	"path/filepath"
	"strings"

	"github.com/kratejs/krate/packages/compiler/ast"
	"github.com/kratejs/krate/packages/compiler/internal/tsstrip"
)

// Hooks of React-lowered modules.
//
// A custom hook in a module lowered like React source (one that imports React
// or a runtime router hook) returns a derived getter when its result reads
// reactive state, and React-lowered callers read it through krateHook(). A
// module that imports nothing from React but calls such a hook
// (`const { query } = usePagesRouter()` in a page) would otherwise read
// `.query` off the getter function. Such a module is lowered like React source
// as well, so the hook result reads the same however the caller is written.
// Hooks of Krate-native modules (which return their own getters) do not
// change their callers.

// projectHookSources returns the specifiers of the imports of prog that bind
// a custom hook name and do not name React, the runtime or a package that
// resolves outside the project (that is decided when the specifier is
// resolved).
func projectHookSources(prog *ast.Program) []string {
	var out []string
	seen := map[string]bool{}
	for _, stmt := range prog.Body {
		imp, ok := stmt.(*ast.ImportStmt)
		if !ok {
			continue
		}
		src := strings.Trim(imp.Source, "\"'")
		if src == "" || seen[src] || reactCompatSpecifier(src) != "" || strings.HasPrefix(src, "@krate/") {
			continue
		}
		binds := imp.Default != "" && isCustomHookName(imp.Default)
		for _, n := range imp.Named {
			local := n.Local
			if local == "" {
				local = n.Remote
			}
			if isCustomHookName(local) {
				binds = true
			}
		}
		if binds {
			seen[src] = true
			out = append(out, src)
		}
	}
	return out
}

// importsReactSource reports whether prog's own imports make RewriteReactDiag
// lower it like React source: an import of React or react-dom that binds an
// API, or a runtime router hook import.
func importsReactSource(prog *ast.Program) bool {
	for _, stmt := range prog.Body {
		imp, ok := stmt.(*ast.ImportStmt)
		if !ok {
			continue
		}
		src := strings.Trim(imp.Source, "\"'")
		switch src {
		case "react", "react-dom", "react-dom/client":
			if imp.Default != "" || imp.Namespace != "" {
				return true
			}
			for _, n := range imp.Named {
				canon := canonicalReactAPI(n.Remote)
				switch {
				case n.Remote == "default" || n.Remote == "*" || n.Remote == "React" || n.Remote == "ReactDOM":
					return true
				case src == "react" && reactAPI(canon), src != "react" && reactDOMAPI(canon):
					return true
				}
			}
		case "@krate/runtime", "@krate/runtime/server":
			for _, n := range imp.Named {
				if routerHooks[n.Remote] {
					return true
				}
			}
		}
	}
	return false
}

// reactHookModule is what reactModule found for one file: whether it is
// lowered like React source, and the project files that decided it.
type reactHookModule struct {
	react bool
	deps  []string
}

// reactSourceLookup returns the lookup rewriteReactDiag uses for the module at
// importer. Every project file it reads is added to deps, so a cached program
// is parsed again when one of them changes.
func (b *Bundler) reactSourceLookup(importer string, deps map[string]bool) func(spec string) bool {
	return func(spec string) bool {
		m := b.reactModule(b.resolveImportForModule(importer, spec), map[string]bool{})
		for _, d := range m.deps {
			deps[d] = true
		}
		return m.react
	}
}

// reactModule classifies the project module at path: it is lowered like React
// source when it imports React or a router hook, or when it calls a hook of a
// module that is.
func (b *Bundler) reactModule(path string, visiting map[string]bool) reactHookModule {
	if path == "" || !isSourceExt(path) {
		return reactHookModule{}
	}
	abs := path
	if !filepath.IsAbs(abs) {
		abs = filepath.Join(b.root, abs)
	}
	abs = filepath.Clean(abs)
	if inNodeModules(abs) || isKrateRuntime(abs) || visiting[abs] {
		return reactHookModule{}
	}
	b.reactModulesMu.Lock()
	m, ok := b.reactModules[abs]
	b.reactModulesMu.Unlock()
	if ok {
		return m
	}
	if b.cache != nil && len(b.overlays) == 0 {
		if m, deps, ok := b.cache.getReactModule(abs); ok {
			b.noteCachedInput("", "", deps)
			b.reactModulesMu.Lock()
			if b.reactModules == nil {
				b.reactModules = map[string]reactHookModule{}
			}
			b.reactModules[abs] = m
			b.reactModulesMu.Unlock()
			return m
		}
	}
	visiting[abs] = true
	defer delete(visiting, abs)

	m = reactHookModule{deps: []string{abs}}
	src, overlaid := b.overlays[abs]
	if !overlaid {
		data, err := b.readInput(abs)
		if err != nil {
			return m
		}
		src = string(data)
	}
	prog, errs := tsstrip.Parse(path, src, b.tsOpts)
	if len(errs) > 0 || prog == nil {
		return m
	}
	if importsReactSource(prog) {
		m.react = true
	} else {
		for _, spec := range projectHookSources(prog) {
			dep := b.reactModule(b.resolveImportForModule(path, spec), visiting)
			m.deps = append(m.deps, dep.deps...)
			if dep.react {
				m.react = true
				break
			}
		}
	}
	b.reactModulesMu.Lock()
	if b.reactModules == nil {
		b.reactModules = map[string]reactHookModule{}
	}
	b.reactModules[abs] = m
	b.reactModulesMu.Unlock()
	if b.cache != nil && len(b.overlays) == 0 {
		depSet := make(map[string]bool, len(m.deps))
		for _, d := range m.deps {
			depSet[d] = true
		}
		b.cache.putReactModule(abs, m, b.snapshotCSSDeps(depSet))
	}
	return m
}
