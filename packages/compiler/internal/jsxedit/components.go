package jsxedit

import (
	"path"
	"sort"
	"strings"

	"github.com/kratejs/krate/packages/compiler/ast"
	"github.com/kratejs/krate/packages/compiler/internal/jsxsrc"
	"github.com/kratejs/krate/packages/compiler/internal/lexer"
)

// ComponentInfo is one component a project file exports.
type ComponentInfo struct {
	Name string `json:"name"`
	// Export is the export name ("default" for a default export).
	Export string `json:"export"`
	File   string `json:"file"`
	Loc    Point  `json:"loc"`
	// PropsType is the source of the props parameter's type ("" when the
	// parameter has none).
	PropsType string `json:"propsType,omitempty"`
	Props     []Prop `json:"props"`
	// Unresolved names the parts of the props type that are not object
	// types of this file (imported types, utility types).
	Unresolved []string `json:"unresolved,omitempty"`
	Usages     int      `json:"usages"`
}

// Prop is one property of a component's props type.
type Prop struct {
	Name     string `json:"name"`
	Type     string `json:"type"`
	Optional bool   `json:"optional"`
	// Options holds the values of a union of string literals.
	Options []string `json:"options,omitempty"`
}

// Components lists the components the files (project-relative path to
// source) export, with their props and the number of JSX usages across the
// files. Files that do not parse are skipped. resolve maps an import
// specifier of a file to the file it names ("" when unknown); nil handles
// relative specifiers and the "@/" and "~/" aliases of src/.
func Components(files map[string]string, resolve func(from, spec string) string) []ComponentInfo {
	if resolve == nil {
		resolve = func(from, spec string) string { return resolveSpec(from, spec, files) }
	}
	paths := make([]string, 0, len(files))
	for p := range files {
		paths = append(paths, p)
	}
	sort.Strings(paths)
	parsed := map[string]*File{}
	var out []ComponentInfo
	index := map[string]int{} // file + "#" + export -> out index
	for _, p := range paths {
		f, err := Parse(p, files[p])
		if err != nil {
			continue
		}
		parsed[p] = f
		for _, c := range f.components() {
			index[p+"#"+c.Export] = len(out)
			out = append(out, c)
		}
	}
	// Usages: JSX elements naming an imported (or same-file) component.
	for _, p := range paths {
		f := parsed[p]
		if f == nil {
			continue
		}
		bind := map[string]int{} // local tag name -> component
		for _, c := range out {
			if c.File == p {
				bind[c.Name] = index[p+"#"+c.Export]
			}
		}
		for _, st := range f.Prog.Body {
			im, ok := st.(*ast.ImportStmt)
			if !ok {
				continue
			}
			target := resolve(p, importSource(im))
			if target == "" {
				continue
			}
			if im.Default != "" {
				if i, ok := index[target+"#default"]; ok {
					bind[im.Default] = i
				}
			}
			for _, n := range im.Named {
				remote := n.Remote
				if remote == "" {
					remote = n.Local
				}
				if i, ok := index[target+"#"+remote]; ok {
					bind[n.Local] = i
				}
			}
			if im.Namespace != "" {
				for _, c := range out {
					if c.File == target && c.Export != "default" {
						bind[im.Namespace+"."+c.Export] = index[target+"#"+c.Export]
					}
				}
			}
		}
		for _, e := range f.els {
			if i, ok := bind[e.El.Opening.Name]; ok {
				out[i].Usages++
			}
		}
	}
	return out
}

// resolveSpec resolves an import specifier of the file from to a file of
// files: relative paths, and the common "@/" and "~/" aliases of src/.
func resolveSpec(from, spec string, files map[string]string) string {
	var base string
	switch {
	case strings.HasPrefix(spec, "."):
		base = path.Join(path.Dir(from), spec)
	case strings.HasPrefix(spec, "@/"), strings.HasPrefix(spec, "~/"):
		base = path.Join("src", spec[2:])
	default:
		return ""
	}
	if _, ok := files[base]; ok {
		return base
	}
	stem := strings.TrimSuffix(base, path.Ext(base))
	for _, ext := range []string{".tsx", ".jsx", ".ts", ".js"} {
		for _, cand := range []string{base + ext, stem + ext, base + "/index" + ext} {
			if _, ok := files[cand]; ok {
				return cand
			}
		}
	}
	return ""
}

// components lists the exported component functions of the file.
func (f *File) components() []ComponentInfo {
	type decl struct {
		name   string
		offset int
		fn     ast.Node
	}
	var decls []decl
	exports := map[string]string{} // local -> export name
	add := func(name string, off int, fn ast.Node, export string) {
		if name == "" || name[0] < 'A' || name[0] > 'Z' || fn == nil {
			return
		}
		decls = append(decls, decl{name, off, fn})
		if export != "" {
			exports[name] = export
		}
	}
	fnOf := func(e ast.Expr) ast.Node {
		if a, ok := e.(*ast.ArrowFn); ok {
			return a
		}
		return nil
	}
	for _, st := range f.Prog.Body {
		switch v := st.(type) {
		case *ast.FnDecl:
			add(v.Name, v.Position.Offset, v, "")
		case *ast.VarStmt:
			for _, d := range v.Decls {
				add(d.Name, v.Position.Offset, fnOf(d.Init), "")
			}
		case *ast.ExportStmt:
			exp := func(name string) string {
				if v.Default {
					return "default"
				}
				return name
			}
			switch d := v.Declaration.(type) {
			case *ast.FnDecl:
				add(d.Name, v.Position.Offset, d, exp(d.Name))
			case *ast.VarStmt:
				for _, x := range d.Decls {
					add(x.Name, v.Position.Offset, fnOf(x.Init), exp(x.Name))
				}
			}
			if v.ReexportSource == "" {
				if v.Default && v.Local != "" {
					exports[v.Local] = "default"
				}
				for _, n := range v.Named {
					remote := n.Remote
					if remote == "" {
						remote = n.Local
					}
					exports[n.Local] = remote
				}
			}
		}
	}
	var out []ComponentInfo
	for _, d := range decls {
		export, ok := exports[d.name]
		if !ok || !rendersJSX(d.fn) {
			continue
		}
		c := ComponentInfo{Name: d.name, Export: export, File: f.Path, Loc: f.Point(d.offset), Props: []Prop{}}
		if typ, start, end := f.propsTypeOf(d.name, d.offset); typ != "" {
			c.PropsType = typ
			c.Props, c.Unresolved = f.membersOfType(start, end, 0)
		}
		out = append(out, c)
	}
	return out
}

func rendersJSX(n ast.Node) bool {
	found := false
	jsxsrc.Walk(n, func(x any, _ []any) bool {
		switch x.(type) {
		case *ast.JSXElement, *ast.JSXFragment:
			found = true
		}
		return !found
	})
	return found
}

// tokensFrom returns the index of the first token at or after off.
func (f *File) tokensFrom(off int) int {
	toks := f.lexTokens()
	return sort.Search(len(toks), func(i int) bool { return toks[i].Offset >= off })
}

func isOpen(k lexer.Kind) bool {
	return k == lexer.LPAREN || k == lexer.LBRACE || k == lexer.LBRACKET || k == lexer.LT
}

func isClose(k lexer.Kind) bool {
	return k == lexer.RPAREN || k == lexer.RBRACE || k == lexer.RBRACKET || k == lexer.GT
}

// propsTypeOf finds the type of the first parameter of the component named
// name declared at off (or the props argument of an FC<...> annotation) and
// returns its text and token range [start, end).
func (f *File) propsTypeOf(name string, off int) (string, int, int) {
	toks := f.lexTokens()
	i := f.tokensFrom(off)
	for i < len(toks) && !(toks[i].Kind == lexer.Identifier && toks[i].Value == name) {
		i++
	}
	if i >= len(toks) {
		return "", 0, 0
	}
	i++
	// const X: FC<Props> = ...
	if i < len(toks) && toks[i].Kind == lexer.COLON {
		j := i + 1
		for j < len(toks) && toks[j].Kind != lexer.ASSIGN && toks[j].Kind != lexer.EOF {
			if toks[j].Kind == lexer.LT || toks[j].Value == "<" {
				s, e := f.balanced(j)
				if e > s {
					return f.Src[toks[s].Offset:toks[e-1].End], s, e
				}
			}
			j++
		}
	}
	// The parameter list: skip type parameters and `= async function`.
	for i < len(toks) && toks[i].Kind != lexer.LPAREN && toks[i].Kind != lexer.EOF {
		if toks[i].Kind == lexer.LT {
			_, ae := f.balanced(i)
			i = ae + 1
			continue
		}
		if toks[i].Kind == lexer.ARROW || toks[i].Kind == lexer.LBRACE {
			return "", 0, 0
		}
		i++
	}
	if i >= len(toks) || toks[i].Kind != lexer.LPAREN {
		return "", 0, 0
	}
	depth := 0
	for j := i; j < len(toks); j++ {
		t := toks[j]
		switch {
		case isOpen(t.Kind) && t.Kind != lexer.LT:
			depth++
		case isClose(t.Kind) && t.Kind != lexer.GT:
			depth--
			if depth == 0 {
				return "", 0, 0
			}
		case depth == 1 && t.Kind == lexer.COMMA:
			return "", 0, 0
		case depth == 1 && t.Kind == lexer.COLON:
			s := j + 1
			e := f.typeEnd(s, func(k lexer.Kind) bool { return k == lexer.COMMA || k == lexer.RPAREN || k == lexer.ASSIGN })
			if e > s {
				return f.Src[toks[s].Offset:toks[e-1].End], s, e
			}
			return "", 0, 0
		}
	}
	return "", 0, 0
}

// balanced returns the token range inside the angle brackets opened at i.
func (f *File) balanced(i int) (int, int) {
	toks := f.lexTokens()
	depth := 0
	for j := i; j < len(toks); j++ {
		switch toks[j].Kind {
		case lexer.LT:
			depth++
		case lexer.GT:
			depth--
			if depth == 0 {
				return i + 1, j
			}
		case lexer.SHR:
			depth -= 2
			if depth <= 0 {
				return i + 1, j
			}
		case lexer.EOF, lexer.ASSIGN:
			return i + 1, i + 1
		}
	}
	return i + 1, i + 1
}

// typeEnd returns the index of the first token at depth 0 from s for which
// stop is true.
func (f *File) typeEnd(s int, stop func(lexer.Kind) bool) int {
	toks := f.lexTokens()
	depth := 0
	for j := s; j < len(toks); j++ {
		k := toks[j].Kind
		if k == lexer.EOF {
			return j
		}
		if depth == 0 && stop(k) {
			return j
		}
		switch {
		case isOpen(k):
			depth++
		case isClose(k):
			depth--
			if depth < 0 {
				return j
			}
		case k == lexer.SHR:
			depth -= 2
		case k == lexer.ARROW && depth == 0:
			// A function type: its return type continues.
		}
	}
	return len(toks)
}

// membersOfType reads the props of the type in tokens [s, e): object
// literal types, and intersections of them and of this file's interfaces
// and type aliases.
func (f *File) membersOfType(s, e, depth int) ([]Prop, []string) {
	toks := f.lexTokens()
	props := []Prop{}
	var unresolved []string
	if depth > 4 {
		return props, nil
	}
	j := s
	for j < e {
		t := toks[j]
		switch {
		case t.Kind == lexer.BIT_AND || t.Kind == lexer.BIT_OR:
			j++
		case t.Kind == lexer.LBRACE:
			end := f.typeEnd(j+1, func(k lexer.Kind) bool { return false })
			props = append(props, f.objectMembers(j+1, end)...)
			j = end + 1
		case isWord(t):
			// A name, maybe qualified and with type arguments.
			k := j + 1
			for k+1 < e && toks[k].Kind == lexer.DOT {
				k += 2
			}
			if k < e && toks[k].Kind == lexer.LT {
				_, ae := f.balanced(k)
				k = ae + 1
			}
			name := f.Src[t.Offset:toks[k-1].End]
			if ps, us, ok := f.namedType(t.Value, depth); ok && k == j+1 || ok && toks[j+1].Kind == lexer.LT {
				props = append(props, ps...)
				unresolved = append(unresolved, us...)
			} else {
				unresolved = append(unresolved, name)
			}
			j = k
		default:
			j++
		}
	}
	return props, unresolved
}

// namedType reads the members of an interface or object type alias of the
// file.
func (f *File) namedType(name string, depth int) ([]Prop, []string, bool) {
	toks := f.lexTokens()
	for i := 0; i+1 < len(toks); i++ {
		if toks[i+1].Value != name || toks[i].Value != "interface" && toks[i].Value != "type" {
			continue
		}
		switch toks[i].Value {
		case "interface":
			j := i + 2
			var ext []int
			for j < len(toks) && toks[j].Kind != lexer.LBRACE && toks[j].Kind != lexer.EOF {
				if toks[j].Kind == lexer.LT {
					_, ae := f.balanced(j)
					j = ae + 1
					continue
				}
				if isWord(toks[j]) && toks[j].Value != "extends" {
					ext = append(ext, j)
				}
				j++
			}
			if j >= len(toks) || toks[j].Kind != lexer.LBRACE {
				return nil, nil, false
			}
			end := f.typeEnd(j+1, func(k lexer.Kind) bool { return false })
			var props []Prop
			var unresolved []string
			for _, x := range ext {
				ps, us := f.membersOfType(x, x+1, depth+1)
				props = append(props, ps...)
				unresolved = append(unresolved, us...)
			}
			props = append(props, f.objectMembers(j+1, end)...)
			return props, unresolved, true
		case "type":
			j := i + 2
			if j < len(toks) && toks[j].Kind == lexer.LT {
				_, ae := f.balanced(j)
				j = ae + 1
			}
			if j >= len(toks) || toks[j].Kind != lexer.ASSIGN {
				continue
			}
			s := j + 1
			e := f.typeEnd(s, func(k lexer.Kind) bool { return k == lexer.SEMI })
			for e > s && toks[e-1].Kind == lexer.EOF {
				e--
			}
			e = f.typeStatementEnd(s, e)
			ps, us := f.membersOfType(s, e, depth+1)
			return ps, us, true
		}
	}
	return nil, nil, false
}

// typeStatementEnd ends a type alias without a semicolon at the line break
// before the next statement.
func (f *File) typeStatementEnd(s, e int) int {
	toks := f.lexTokens()
	depth := 0
	for j := s; j < e; j++ {
		k := toks[j].Kind
		if j > s && depth == 0 && toks[j].NewlineBefore {
			prev := toks[j-1].Kind
			if prev != lexer.BIT_OR && prev != lexer.BIT_AND && k != lexer.BIT_OR && k != lexer.BIT_AND {
				return j
			}
		}
		switch {
		case isOpen(k):
			depth++
		case isClose(k):
			depth--
		}
	}
	return e
}

// objectMembers reads the members of an object type body, tokens [s, e).
func (f *File) objectMembers(s, e int) []Prop {
	toks := f.lexTokens()
	var props []Prop
	j := s
	for j < e {
		t := toks[j]
		if t.Kind == lexer.SEMI || t.Kind == lexer.COMMA {
			j++
			continue
		}
		if t.Value == "readonly" && j+1 < e && toks[j+1].Kind != lexer.COLON && toks[j+1].Kind != lexer.QUEST {
			j++
			continue
		}
		name := t.Value
		if t.Kind == lexer.String {
			name = strings.Trim(name, `"'`)
		}
		if t.Kind == lexer.LBRACKET {
			// An index signature: skip it.
			j = f.memberEnd(j, e)
			continue
		}
		p := Prop{Name: name}
		k := j + 1
		if k < e && (toks[k].Kind == lexer.QUEST || toks[k].Kind == lexer.QUESTION_DOT) {
			p.Optional = true
			if toks[k].Kind == lexer.QUESTION_DOT {
				// `a?.` never occurs in a type; treat as `?`.
				k++
				continue
			}
			k++
		}
		end := f.memberEnd(k, e)
		switch {
		case k < e && toks[k].Kind == lexer.COLON:
			ts, te := k+1, end
			for te > ts && (toks[te-1].Kind == lexer.SEMI || toks[te-1].Kind == lexer.COMMA) {
				te--
			}
			if te > ts {
				p.Type = strings.TrimSpace(f.Src[toks[ts].Offset:toks[te-1].End])
				p.Options = stringUnion(toks[ts:te])
			}
		case k < e && toks[k].Kind == lexer.LPAREN:
			p.Type = strings.TrimSpace(f.Src[toks[k].Offset:toks[end-1].End])
		}
		if p.Name != "" {
			props = append(props, p)
		}
		j = end
	}
	return props
}

// memberEnd returns the index just past the member starting at s: up to a
// `;` or `,` at depth 0, or a line break before the next member.
func (f *File) memberEnd(s, e int) int {
	toks := f.lexTokens()
	depth := 0
	for j := s; j < e; j++ {
		k := toks[j].Kind
		if depth == 0 && (k == lexer.SEMI || k == lexer.COMMA) {
			return j + 1
		}
		if depth == 0 && j > s && toks[j].NewlineBefore {
			prev := toks[j-1].Kind
			if prev != lexer.BIT_OR && prev != lexer.BIT_AND && prev != lexer.COLON && prev != lexer.ARROW &&
				k != lexer.BIT_OR && k != lexer.BIT_AND && k != lexer.ARROW && k != lexer.DOT {
				return j
			}
		}
		switch {
		case isOpen(k):
			depth++
		case isClose(k):
			depth--
		case k == lexer.SHR:
			depth -= 2
		}
	}
	return e
}

// stringUnion returns the values of a union of string literals.
func stringUnion(toks []lexer.Token) []string {
	var out []string
	for _, t := range toks {
		switch t.Kind {
		case lexer.BIT_OR:
		case lexer.String:
			out = append(out, strings.Trim(t.Value, "\"'`"))
		default:
			return nil
		}
	}
	return out
}

// isWord reports whether t is a name or keyword (types such as string are
// keyword tokens).
func isWord(t lexer.Token) bool {
	if t.Kind == lexer.String || t.Kind == lexer.Number || t.Value == "" {
		return false
	}
	c := t.Value[0]
	return c == '_' || c == '$' || c >= 'a' && c <= 'z' || c >= 'A' && c <= 'Z'
}
