package migrate

import (
	"encoding/json"
	"os"
	"path/filepath"
	"regexp"
	"strings"
)

// Lenis.
//
// @krate/scroll has the API of lenis, lenis/react and lenis/snap (and of the
// older @studio-freight/lenis and @studio-freight/react-lenis packages):
// <ReactLenis> compiles with a Krate page, runs as a Preact island in a "use
// client" component, and a root instance scrolls the SPA router's soft
// navigations. The imports are pointed at @krate/scroll. lenis/react's
// component is also exported as `Lenis` and as the default export there,
// which @krate/scroll exports as ReactLenis (its `Lenis` and default export
// are the class), so those bindings are renamed. Vue and Nuxt entries stay.

const krateScrollModule = "@krate/scroll"

// lenisCoreModules have the lenis class API (default export Lenis).
var lenisCoreModules = []string{"lenis", "@studio-freight/lenis"}

// lenisReactModules have the lenis/react API.
var lenisReactModules = []string{"lenis/react", "@studio-freight/react-lenis"}

// lenisModuleTargets maps the other lenis entry points @krate/scroll provides.
var lenisModuleTargets = map[string]string{
	"lenis/snap":                           "@krate/scroll/snap",
	"lenis/dist/lenis.css":                 "@krate/scroll/style.css",
	"@studio-freight/lenis/dist/lenis.css": "@krate/scroll/style.css",
}

// krateScrollNames are the lenis and lenis/react exports @krate/scroll
// provides, values and types. TestKrateScrollNamesExist keeps the list in step
// with packages/scroll.
var krateScrollNames = setOf(
	// lenis
	"Lenis", "default",
	"LenisOptions", "ScrollToOptions", "ScrollCallback", "VirtualScrollCallback", "VirtualScrollData",
	"EasingFunction", "Orientation", "GestureOrientation", "LenisEvent", "Scrolling", "UserData",
	// lenis/react
	"ReactLenis", "useLenis", "LenisContext", "LenisProps", "LenisRef", "LenisContextValue",
)

// lenisImportStmt matches an import of a lenis module; groups: the clause and
// the specifier.
var lenisImportStmt = regexp.MustCompile(`(?m)^([ \t]*import\s+)((?:type\s+)?[\w$*{}\s,]*?)(\s*from\s*["'])(lenis(?:/[\w./-]+)?|@studio-freight/(?:react-)?lenis(?:/[\w./-]+)?)(["'])`)

// lenisSideEffectImport matches `import "lenis/dist/lenis.css"`.
var lenisSideEffectImport = regexp.MustCompile(`(?m)^([ \t]*import\s*["'])(lenis/dist/lenis\.css|@studio-freight/lenis/dist/lenis\.css)(["'])`)

func isLenisReact(spec string) bool {
	for _, m := range lenisReactModules {
		if spec == m {
			return true
		}
	}
	return false
}

func isLenisCore(spec string) bool {
	for _, m := range lenisCoreModules {
		if spec == m {
			return true
		}
	}
	return false
}

// rewriteLenisReactClause turns a lenis/react import clause into one for
// @krate/scroll: the default import and `Lenis` become ReactLenis.
func rewriteLenisReactClause(clause string) (string, []string) {
	clause = strings.TrimSpace(clause)
	typeOnly := strings.HasPrefix(clause, "type ")
	if typeOnly {
		clause = strings.TrimSpace(strings.TrimPrefix(clause, "type "))
	}
	var def, named string
	if i := strings.Index(clause, "{"); i >= 0 {
		def = strings.TrimSuffix(strings.TrimSpace(clause[:i]), ",")
		named = clause[i:]
	} else {
		def = clause
	}
	def = strings.TrimSpace(def)
	var specs, names []string
	if def != "" && !strings.HasPrefix(def, "*") {
		specs = append(specs, "ReactLenis as "+def)
		names = append(names, "default")
	} else if def != "" {
		return clause, nil // a namespace import keeps its shape
	}
	if named != "" {
		inner := strings.TrimSuffix(strings.TrimPrefix(strings.TrimSpace(named), "{"), "}")
		for _, part := range strings.Split(inner, ",") {
			part = strings.TrimSpace(part)
			if part == "" {
				continue
			}
			prefix := ""
			if strings.HasPrefix(part, "type ") {
				prefix = "type "
				part = strings.TrimSpace(strings.TrimPrefix(part, "type "))
			}
			fields := strings.Fields(part)
			imported, local := fields[0], fields[0]
			if len(fields) == 3 && fields[1] == "as" {
				local = fields[2]
			}
			names = append(names, imported)
			switch {
			case imported == "Lenis" || imported == "default":
				specs = append(specs, prefix+"ReactLenis as "+local)
			case imported == local:
				specs = append(specs, prefix+imported)
			default:
				specs = append(specs, prefix+imported+" as "+local)
			}
		}
	}
	out := "{ " + strings.Join(specs, ", ") + " }"
	if typeOnly {
		out = "type " + out
	}
	return out, names
}

// migrateLenis points lenis imports at @krate/scroll.
func migrateLenis(rep *Report, root string) {
	moved := 0
	var used []string
	for i := range rep.Files {
		f := &rep.Files[i]
		if len(f.Content) == 0 || f.Kind == KindPublic || f.Kind == KindPackage || !isModuleSource(fileLabel(f)) {
			continue
		}
		src := string(f.Content)
		if !strings.Contains(src, "lenis") {
			continue
		}
		changed := false
		var blockers []string
		src = lenisImportStmt.ReplaceAllStringFunc(src, func(stmt string) string {
			m := lenisImportStmt.FindStringSubmatch(stmt)
			head, clause, from, spec, close := m[1], m[2], m[3], m[4], m[5]
			switch {
			case isLenisCore(spec):
				changed = true
				names, _ := threeClauseNames(src, clause)
				used = append(used, names...)
				return head + clause + from + krateScrollModule + close
			case isLenisReact(spec):
				changed = true
				newClause, names := rewriteLenisReactClause(clause)
				used = append(used, names...)
				if strings.Contains(newClause, "*") {
					blockers = append(blockers, "imports "+spec+" as a namespace: its Lenis component is ReactLenis in @krate/scroll")
				}
				return head + newClause + from + krateScrollModule + close
			default:
				if target, ok := lenisModuleTargets[spec]; ok {
					changed = true
					return head + clause + from + target + close
				}
				blockers = append(blockers, "imports "+spec+", which @krate/scroll does not provide (it has lenis, lenis/react and lenis/snap)")
				return stmt
			}
		})
		src = lenisSideEffectImport.ReplaceAllStringFunc(src, func(stmt string) string {
			m := lenisSideEffectImport.FindStringSubmatch(stmt)
			changed = true
			return m[1] + lenisModuleTargets[m[2]] + m[3]
		})
		for _, b := range blockers {
			rep.Manual = append(rep.Manual, ManualItem{
				Source: fileLabel(f),
				Reason: "lenis: this module " + b,
				Hint:   "use the @krate/scroll API; see https://krate.js.org/docs/features/smooth-scroll/",
			})
		}
		if !changed {
			continue
		}
		f.Content = []byte(src)
		f.Rewrites = append(f.Rewrites, "rewrote lenis imports to @krate/scroll: smooth scrolling without React, through the SPA router")
		moved++
	}
	if moved == 0 {
		return
	}
	for _, n := range uniqueSorted(used) {
		if !krateScrollNames[n] {
			rep.Warnings = append(rep.Warnings, "lenis: "+n+" is imported from lenis but @krate/scroll does not export it")
		}
	}
	rep.Warnings = append(rep.Warnings, "moved "+plural(moved, "module")+" from lenis to @krate/scroll; remove lenis from package.json once nothing else imports it")
	addKrateScrollDependency(rep, root)
}

// addKrateScrollDependency adds @krate/scroll to the planned package.json, or
// asks for it when the migration does not update package.json.
func addKrateScrollDependency(rep *Report, root string) {
	for i := range rep.Files {
		f := &rep.Files[i]
		if f.Kind != KindPackage || len(f.Content) == 0 {
			continue
		}
		var pkg map[string]any
		if json.Unmarshal(f.Content, &pkg) != nil {
			break
		}
		deps, _ := pkg["dependencies"].(map[string]any)
		if deps == nil {
			deps = map[string]any{}
		}
		if _, ok := deps[krateScrollModule]; ok {
			return
		}
		spec := rep.specs.spec(krateScrollModule)
		deps[krateScrollModule] = spec
		pkg["dependencies"] = deps
		data, err := marshalPackageJSON(f.Content, pkg)
		if err != nil {
			break
		}
		f.Content = data
		f.Rewrites = append(f.Rewrites, "dependencies added: "+krateScrollModule+"@"+spec+" (replaces lenis)")
		return
	}
	if data, err := os.ReadFile(filepath.Join(root, "package.json")); err == nil && strings.Contains(string(data), `"`+krateScrollModule+`"`) {
		return
	}
	rep.Manual = append(rep.Manual, ManualItem{
		Source: "package.json",
		Reason: "the smooth scroll modules now import @krate/scroll, which is not a dependency yet",
		Hint:   "pnpm add @krate/scroll (or re-run without --no-update-package)",
	})
}
