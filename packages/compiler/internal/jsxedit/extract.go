package jsxedit

import (
	"fmt"
	"path"
	"sort"
	"strings"

	"github.com/kratejs/krate/packages/compiler/ast"
	"github.com/kratejs/krate/packages/compiler/internal/jsxsrc"
	"github.com/kratejs/krate/packages/compiler/internal/lexer"
)

// jsGlobals are names an extracted subtree may use without an import.
var jsGlobals = map[string]bool{
	"undefined": true, "NaN": true, "Infinity": true, "globalThis": true, "window": true, "document": true,
	"console": true, "Math": true, "JSON": true, "Date": true, "Number": true, "String": true, "Boolean": true,
	"Array": true, "Object": true, "Promise": true, "Intl": true, "Symbol": true, "Map": true, "Set": true,
	"RegExp": true, "Error": true, "URL": true, "URLSearchParams": true, "encodeURIComponent": true,
	"decodeURIComponent": true, "parseInt": true, "parseFloat": true, "isNaN": true, "navigator": true,
	"location": true, "fetch": true, "setTimeout": true, "clearTimeout": true, "requestAnimationFrame": true,
	"alert": true, "localStorage": true, "sessionStorage": true, "event": true,
	// Tags the Krate compiler provides.
	"Head": true, "Link": true, "Icon": true, "Image": true, "Script": true, "Style": true,
	"SyntaxHighlight": true, "Suspense": true, "Fragment": true, "Slot": true,
}

// freeNames returns the names root uses that it does not declare itself, in
// order of first use.
func freeNames(root ast.Node) []string {
	declared := map[string]bool{}
	var used []string
	seen := map[string]bool{}
	use := func(n string) {
		if n != "" && !seen[n] {
			seen[n] = true
			used = append(used, n)
		}
	}
	declare := func(names ...string) {
		for _, n := range names {
			declared[n] = true
		}
	}
	patternNames := func(p string) {
		for _, t := range lexer.New(p).Tokenize() {
			if t.Kind == lexer.Identifier {
				declare(t.Value)
			}
		}
	}
	jsxsrc.Walk(root, func(n any, stack []any) bool {
		switch v := n.(type) {
		case *ast.Identifier:
			if len(stack) > 0 {
				if m, ok := stack[len(stack)-1].(*ast.MemberExpr); ok && m.Property == ast.Expr(v) && !m.Computed {
					return true
				}
			}
			use(v.Name)
		case *ast.Param:
			declare(v.Name)
			patternNames(v.Pattern)
		case *ast.VarDecl:
			declare(v.Name)
			declare(v.Names...)
			patternNames(v.Pattern)
		case *ast.FnDecl:
			declare(v.Name)
		case *ast.ArrowFn:
			declare(v.Name)
		case *ast.JSXElement:
			name := v.Opening.Name
			if !jsxsrc.IsIntrinsic(name) {
				if i := strings.IndexByte(name, '.'); i >= 0 {
					name = name[:i]
				}
				use(name)
			}
		}
		return true
	})
	var out []string
	for _, n := range used {
		if !declared[n] && n != "this" && n != "arguments" {
			out = append(out, n)
		}
	}
	return out
}

// localBindings lists the names the file binds at the top level.
func (f *File) topLevelNames() map[string]bool {
	names := map[string]bool{}
	for _, st := range f.Prog.Body {
		switch v := st.(type) {
		case *ast.ImportStmt:
			names[v.Default], names[v.Namespace] = true, true
			for _, n := range v.Named {
				names[n.Local] = true
			}
		case *ast.FnDecl:
			names[v.Name] = true
		case *ast.ClassDecl:
			names[v.Name] = true
		case *ast.VarStmt:
			for _, d := range v.Decls {
				names[d.Name] = true
				for _, n := range d.Names {
					names[n] = true
				}
			}
		case *ast.ExportStmt:
			switch d := v.Declaration.(type) {
			case *ast.FnDecl:
				names[d.Name] = true
			case *ast.ClassDecl:
				names[d.Name] = true
			case *ast.VarStmt:
				for _, x := range d.Decls {
					names[x.Name] = true
					for _, n := range x.Names {
						names[n] = true
					}
				}
			}
		}
	}
	delete(names, "")
	return names
}

// importOf returns the import declaration that binds local.
func (f *File) importOf(local string) (*ast.ImportStmt, string) {
	for _, st := range f.Prog.Body {
		im, ok := st.(*ast.ImportStmt)
		if !ok {
			continue
		}
		if im.Default == local {
			return im, "default"
		}
		if im.Namespace == local {
			return im, "namespace"
		}
		for _, n := range im.Named {
			if n.Local == local {
				remote := n.Remote
				if remote == "" {
					remote = local
				}
				return im, remote
			}
		}
	}
	return nil, ""
}

// rebase rewrites a relative import specifier of the file from so it
// resolves the same from the file to.
func rebase(spec, from, to string) string {
	if !strings.HasPrefix(spec, ".") {
		return spec
	}
	target := path.Join(path.Dir(from), spec)
	rel := relSlash(path.Dir(to), target)
	if !strings.HasPrefix(rel, ".") {
		rel = "./" + rel
	}
	return rel
}

func validComponentName(name string) bool {
	if name == "" || name[0] < 'A' || name[0] > 'Z' {
		return false
	}
	for _, r := range name {
		if !(r == '_' || r == '$' || r >= 'a' && r <= 'z' || r >= 'A' && r <= 'Z' || r >= '0' && r <= '9') {
			return false
		}
	}
	return true
}

func (e *editor) extract(f *File, el *ast.JSXElement, op Op) (int, error) {
	if !validComponentName(op.Name) {
		return 0, fmt.Errorf("give name, a PascalCase component name")
	}
	p := path.Clean(strings.ReplaceAll(op.Path, "\\", "/"))
	if op.Path == "" || path.IsAbs(p) || p == ".." || strings.HasPrefix(p, "../") {
		return 0, fmt.Errorf("give path, a project-relative .tsx or .jsx file")
	}
	if ext := path.Ext(p); ext != ".tsx" && ext != ".jsx" {
		return 0, fmt.Errorf("path must end in .tsx or .jsx")
	}
	if p == e.path || e.extra[p] != "" || e.env.Exists != nil && e.env.Exists(p) {
		return 0, fmt.Errorf("%s already exists", p)
	}
	if f.topLevelNames()[op.Name] {
		return 0, fmt.Errorf("%s is already a name in %s", op.Name, f.Path)
	}
	if _, _, _, ok := f.parent(el); !ok {
		if inMap, _, _ := f.context(el); inMap {
			return 0, fmt.Errorf("<%s> is rendered by a .map callback and uses the row's values; extract it by hand", el.Opening.Name)
		}
	}
	// Imports the subtree needs move with it; other names it uses are local
	// to this file and are refused in this version.
	type need struct {
		local, remote string
		im            *ast.ImportStmt
	}
	var needs []need
	var local []string
	for _, n := range freeNames(el) {
		if im, remote := f.importOf(n); im != nil {
			needs = append(needs, need{n, remote, im})
			continue
		}
		if jsGlobals[n] {
			continue
		}
		local = append(local, n)
	}
	if len(local) > 0 {
		return 0, fmt.Errorf("the subtree uses %s, defined in %s; extractComponent moves self-contained JSX only (pass these as props by hand, or move them first)", strings.Join(local, ", "), f.Path)
	}
	// The new file: its imports, grouped by module, then the component.
	bySource := map[string]*ImportSpec{}
	var sources []string
	var nsLines []string
	for _, n := range needs {
		spec := rebase(importSource(n.im), f.Path, p)
		if n.remote == "namespace" {
			nsLines = append(nsLines, "import * as "+n.local+" from "+jsQuote(spec)+";")
			continue
		}
		is := bySource[spec]
		if is == nil {
			is = &ImportSpec{From: spec}
			bySource[spec] = is
			sources = append(sources, spec)
		}
		switch {
		case n.remote == "default":
			is.Default = n.local
		case n.remote == n.local:
			is.Names = append(is.Names, n.local)
		default:
			is.Names = append(is.Names, n.remote+" as "+n.local)
		}
	}
	sort.Strings(sources)
	var lines []string
	for _, s := range sources {
		is := bySource[s]
		lines = append(lines, importLine(is.Default, is.Names, is.From))
	}
	lines = append(lines, nsLines...)
	subtree := f.Src[el.Position.Offset:el.End]
	subtree = reindent(subtree, f.indentOf(el.Position.Offset), "    ", "\n")
	var b strings.Builder
	for _, l := range lines {
		b.WriteString(l + "\n")
	}
	if len(lines) > 0 {
		b.WriteString("\n")
	}
	b.WriteString("export function " + op.Name + "() {\n")
	if strings.Contains(subtree, "\n") {
		b.WriteString("  return (\n    " + subtree + "\n  );\n")
	} else {
		b.WriteString("  return " + subtree + ";\n")
	}
	b.WriteString("}\n")
	content := b.String()
	if f.isCRLF() {
		content = strings.ReplaceAll(content, "\n", "\r\n")
	}
	if _, err := Parse(p, content); err != nil {
		return 0, fmt.Errorf("the new component would not parse: %v", err)
	}
	e.extra[p] = content
	e.order = append(e.order, p)

	start := el.Position.Offset
	list := []splice{{el.Position.Offset, el.End, "<" + op.Name + " />"}}
	imp, err := f.importSplices(el, []ImportSpec{{From: relImport(f.Path, p), Names: []string{op.Name}}})
	if err != nil {
		return 0, err
	}
	for _, s := range imp {
		if s.start <= start {
			start += len(s.text) - (s.end - s.start)
		}
	}
	e.apply(append(list, imp...)...)
	return start, nil
}
