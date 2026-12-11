// Package jsxsrc maps rendered elements back to their JSX source in dev
// builds (opt-in, see Enabled).
//
// With dev source locations on, every intrinsic element written in the
// project's own source carries data-krate-src="<root-relative path>:<line>:<col>"
// (1-based line, 1-based column in UTF-16 units, the position of the opening
// tag's `<`, the same as ast.Pos). The root elements of a .map callback or of
// a conditional branch also carry data-krate-dyn (see Dyn), and the root
// elements a component instance renders carry data-krate-comp naming the
// chain of call sites (see CompToken). Production builds never set any of it.
package jsxsrc

import (
	"os"
	"path/filepath"
	"reflect"
	"sort"
	"strconv"
	"strings"

	"github.com/kratejs/krate/packages/compiler/ast"
	"github.com/kratejs/krate/packages/compiler/internal/escape"
	"github.com/kratejs/krate/packages/compiler/internal/lexer"
	"github.com/kratejs/krate/packages/compiler/internal/parser"
)

// Attribute names.
const (
	AttrSrc  = "data-krate-src"
	AttrComp = "data-krate-comp"
	AttrDyn  = "data-krate-dyn"
)

// EnvVar turns dev source locations on for `krate dev` when set to "1"
// (or "true").
const EnvVar = "KRATE_DEV_SOURCE_LOCATIONS"

// Dyn tokens. An element that is a root of several nested constructs holds
// them space separated, outermost first ("map cond").
const (
	DynMap  = "map"
	DynCond = "cond"
)

// CompSep separates the call sites of data-krate-comp, outermost first.
const CompSep = ";"

// EnvEnabled reports whether EnvVar asks for dev source locations.
func EnvEnabled() bool {
	switch strings.ToLower(strings.TrimSpace(os.Getenv(EnvVar))) {
	case "1", "true", "yes", "on":
		return true
	}
	return false
}

// Location formats the source location of a position in the file rel.
func Location(rel string, p ast.Pos) string {
	return rel + ":" + strconv.Itoa(p.Line) + ":" + strconv.Itoa(p.Col)
}

// CompToken is one call site of data-krate-comp: Name@path:line:col.
func CompToken(name, loc string) string {
	return name + "@" + loc
}

// RelPath returns the root-relative slash path of abs when it is project
// source: inside root and not under node_modules.
func RelPath(root, abs string) (string, bool) {
	if root == "" || abs == "" {
		return "", false
	}
	if !filepath.IsAbs(abs) {
		abs = filepath.Join(root, abs)
	}
	rel, ok := relWithin(root, abs)
	if !ok {
		// The root or the file may reach the same place through a symlink
		// (macOS temp dirs live under /var, which is /private/var).
		realRoot, err := filepath.EvalSymlinks(root)
		if err != nil {
			return "", false
		}
		realAbs := abs
		if p, err := filepath.EvalSymlinks(abs); err == nil {
			realAbs = p
		}
		if rel, ok = relWithin(realRoot, realAbs); !ok {
			return "", false
		}
	}
	rel = filepath.ToSlash(rel)
	for _, seg := range strings.Split(rel, "/") {
		// Dependencies and generated directories (.krate, .cache, ...).
		if seg == "node_modules" || strings.HasPrefix(seg, ".") {
			return "", false
		}
	}
	return rel, true
}

// relWithin is abs relative to root when abs is inside root.
func relWithin(root, abs string) (string, bool) {
	rel, err := filepath.Rel(filepath.Clean(root), filepath.Clean(abs))
	if err != nil || rel == ".." || strings.HasPrefix(rel, ".."+string(filepath.Separator)) || filepath.IsAbs(rel) {
		return "", false
	}
	return rel, true
}

// IsIntrinsic reports whether a JSX tag name is a DOM element (`div`,
// `my-el`, `svg:rect`) rather than a component (`Card`, `ui.Card`).
func IsIntrinsic(name string) bool {
	if name == "" || strings.Contains(name, ".") {
		return false
	}
	c := name[0]
	return c >= 'a' && c <= 'z'
}

// unmarked are intrinsic elements that never get a location: the document
// and head elements, raw text and template elements.
var unmarked = map[string]bool{
	"html": true, "head": true, "body": true, "meta": true, "link": true, "title": true,
	"script": true, "style": true, "base": true, "noscript": true, "template": true,
	"slot": true, "krate-head": true,
}

// Marked reports whether an element with this tag gets data-krate-src.
func Marked(name string) bool {
	return IsIntrinsic(name) && !unmarked[strings.ToLower(name)]
}

// Element is one JSX element of a program.
type Element struct {
	El *ast.JSXElement
	// Dyn lists the constructs the element is a root of, outermost first.
	Dyn []string
}

// DynValue is the data-krate-dyn value of the element ("" for none).
func (e Element) DynValue() string { return strings.Join(e.Dyn, " ") }

// Elements returns every JSX element of prog in source order.
func Elements(prog *ast.Program) []Element {
	if prog == nil {
		return nil
	}
	dyn := map[*ast.JSXElement][]string{}
	var els []*ast.JSXElement
	Walk(prog, func(n any, _ []any) bool {
		switch v := n.(type) {
		case *ast.JSXElement:
			els = append(els, v)
		case *ast.CallExpr:
			if fn := MapCallback(v); fn != nil {
				for _, e := range FnResults(fn) {
					Roots(e, func(el *ast.JSXElement) { dyn[el] = appendOnce(dyn[el], DynMap) })
				}
			}
		case *ast.ConditionalExpr:
			add := func(el *ast.JSXElement) { dyn[el] = appendOnce(dyn[el], DynCond) }
			Roots(v.Consequent, add)
			Roots(v.Alternate, add)
		case *ast.BinaryExpr:
			if v.Op == "&&" || v.Op == "||" || v.Op == "??" {
				add := func(el *ast.JSXElement) { dyn[el] = appendOnce(dyn[el], DynCond) }
				Roots(v.Right, add)
				if v.Op != "&&" {
					Roots(v.Left, add)
				}
			}
		}
		return true
	})
	sort.SliceStable(els, func(i, j int) bool { return els[i].Position.Offset < els[j].Position.Offset })
	out := make([]Element, 0, len(els))
	seen := map[*ast.JSXElement]bool{}
	for _, el := range els {
		if seen[el] {
			continue
		}
		seen[el] = true
		out = append(out, Element{El: el, Dyn: dyn[el]})
	}
	return out
}

func appendOnce(list []string, s string) []string {
	for _, x := range list {
		if x == s {
			return list
		}
	}
	return append(list, s)
}

// MapCallback returns the callback of `xs.map(fn)` / `xs.flatMap(fn)`.
func MapCallback(c *ast.CallExpr) *ast.ArrowFn {
	m, ok := c.Callee.(*ast.MemberExpr)
	if !ok || m.Computed || len(c.Args) == 0 {
		return nil
	}
	id, ok := m.Property.(*ast.Identifier)
	if !ok || (id.Name != "map" && id.Name != "flatMap") {
		return nil
	}
	fn, _ := c.Args[0].(*ast.ArrowFn)
	return fn
}

// FnResults returns the expressions a function returns: the body of an
// expression arrow, or the values of the return statements of its body
// (not those of nested functions).
func FnResults(fn *ast.ArrowFn) []ast.Expr {
	if fn == nil {
		return nil
	}
	var out []ast.Expr
	var stmts func([]ast.Stmt)
	stmts = func(list []ast.Stmt) {
		for _, s := range list {
			switch v := s.(type) {
			case *ast.ReturnStmt:
				if v.Value != nil {
					out = append(out, v.Value)
				}
			case *ast.ExprStmt:
				if fn.Expression {
					out = append(out, v.Expression)
				}
			case *ast.BlockStmt:
				stmts(v.Body)
			case *ast.IfStmt:
				stmts(v.Consequent)
				stmts(v.Alternate)
			}
		}
	}
	stmts(fn.Body)
	return out
}

// Roots calls add for each element e renders at its top level: e itself, the
// elements of a fragment, and the roots of conditional branches.
func Roots(e ast.Expr, add func(*ast.JSXElement)) {
	switch v := e.(type) {
	case *ast.JSXElement:
		add(v)
	case *ast.JSXFragment:
		rootsOfChildren(v.Children, add)
	case *ast.ConditionalExpr:
		Roots(v.Consequent, add)
		Roots(v.Alternate, add)
	case *ast.BinaryExpr:
		if v.Op == "&&" || v.Op == "||" || v.Op == "??" {
			Roots(v.Right, add)
			if v.Op != "&&" {
				Roots(v.Left, add)
			}
		}
	case *ast.ParenExpr:
		Roots(v.Expr, add)
	case *ast.TypeAssertion:
		Roots(v.Expr, add)
	}
}

func rootsOfChildren(children []ast.JSXChild, add func(*ast.JSXElement)) {
	for _, c := range children {
		switch v := c.(type) {
		case *ast.JSXElementChild:
			add(v.Element)
		case *ast.JSXFragmentChild:
			rootsOfChildren(v.Fragment.Children, add)
		case *ast.JSXExprContainer:
			Roots(v.Expression, add)
		}
	}
}

var (
	posType    = reflect.TypeOf(ast.Pos{})
	astPkgPath = reflect.TypeOf(ast.Pos{}).PkgPath()
)

// Walk visits every AST node reachable from root in field order, with the
// stack of its ancestors (outermost first). Returning false skips the
// node's children.
func Walk(root any, visit func(n any, stack []any) bool) {
	seen := map[uintptr]bool{}
	var stack []any
	var walk func(v reflect.Value)
	walk = func(v reflect.Value) {
		switch v.Kind() {
		case reflect.Pointer:
			if v.IsNil() {
				return
			}
			el := v.Type().Elem()
			if el.Kind() != reflect.Struct || el.PkgPath() != astPkgPath || el == posType {
				return
			}
			ptr := v.Pointer()
			if seen[ptr] {
				return
			}
			seen[ptr] = true
			n := v.Interface()
			if !visit(n, stack) {
				return
			}
			stack = append(stack, n)
			walk(v.Elem())
			stack = stack[:len(stack)-1]
		case reflect.Interface:
			if !v.IsNil() {
				walk(v.Elem())
			}
		case reflect.Struct:
			if v.Type() == posType {
				return
			}
			for i := 0; i < v.NumField(); i++ {
				walk(v.Field(i))
			}
		case reflect.Slice, reflect.Array:
			for i := 0; i < v.Len(); i++ {
				walk(v.Index(i))
			}
		case reflect.Map:
			keys := v.MapKeys()
			sort.Slice(keys, func(i, j int) bool { return keys[i].String() < keys[j].String() })
			for _, k := range keys {
				walk(v.MapIndex(k))
			}
		}
	}
	walk(reflect.ValueOf(root))
}

// Annotate marks the JSX of prog, a module of the project file rel: every
// element gets its Src, and every marked intrinsic element gets the
// data-krate-src (and data-krate-dyn) attributes. It returns the number of
// elements given attributes. A program annotated before is left alone.
func Annotate(prog *ast.Program, rel string) int {
	n := 0
	link := builtinLink(prog)
	for _, e := range Elements(prog) {
		el := e.El
		if el.Opening == nil || el.Position.Line <= 0 || el.Src != "" {
			continue
		}
		el.Src = Location(rel, el.Position)
		// The built-in <Link> renders an <a> with the attributes it is given.
		if !(Marked(el.Opening.Name) || link && el.Opening.Name == "Link") || hasAttr(el, AttrSrc) {
			continue
		}
		attrs := []*ast.JSXAttr{strAttr(AttrSrc, el.Src)}
		if d := e.DynValue(); d != "" && !hasAttr(el, AttrDyn) {
			attrs = append(attrs, strAttr(AttrDyn, d))
		}
		el.Opening.Attributes = append(attrs, el.Opening.Attributes...)
		n++
	}
	return n
}

// builtinLink reports whether <Link> in prog is the compiler's built-in tag:
// no import or function of the file binds another Link.
func builtinLink(prog *ast.Program) bool {
	for _, st := range prog.Body {
		switch v := st.(type) {
		case *ast.ImportStmt:
			if src := strings.Trim(v.Source, "\"'`"); src == "@krate/runtime" || src == "@krate/core" {
				continue
			}
			if v.Default == "Link" || v.Namespace == "Link" {
				return false
			}
			for _, n := range v.Named {
				if n.Local == "Link" {
					return false
				}
			}
		case *ast.FnDecl:
			if v.Name == "Link" {
				return false
			}
		case *ast.VarStmt:
			for _, d := range v.Decls {
				if d != nil && d.Name == "Link" {
					return false
				}
			}
		case *ast.ExportStmt:
			if fn, ok := v.Declaration.(*ast.FnDecl); ok && fn.Name == "Link" {
				return false
			}
			if vs, ok := v.Declaration.(*ast.VarStmt); ok {
				for _, d := range vs.Decls {
					if d != nil && d.Name == "Link" {
						return false
					}
				}
			}
		}
	}
	return true
}

func strAttr(name, value string) *ast.JSXAttr {
	return &ast.JSXAttr{Name: name, Value: &ast.Literal{Kind: ast.StringLit, Value: value}}
}

func hasAttr(el *ast.JSXElement, name string) bool {
	for _, a := range el.Opening.Attributes {
		if a != nil && !a.Spread && a.Name == name {
			return true
		}
	}
	return false
}

// Parse parses a project source file with the Krate parser, without the
// TypeScript stripping pass, so every offset in the result refers to src.
func Parse(path, src string) (*ast.Program, []error) {
	p := parser.New(lexer.ForFile(path, src).Tokenize())
	p.Filename = path
	p.SetSource(src)
	prog := p.ParseProgram()
	return prog, p.Errors()
}

// InjectSource returns src with the data-krate-src and data-krate-dyn
// attributes written into each marked intrinsic element, for the pipelines
// that compile source text (external islands). It returns src unchanged
// when the file does not parse.
func InjectSource(path, src, rel string) string {
	if !strings.Contains(src, "<") {
		return src
	}
	prog, errs := Parse(path, src)
	if len(errs) > 0 || prog == nil {
		return src
	}
	type ins struct {
		at   int
		text string
	}
	var list []ins
	for _, e := range Elements(prog) {
		el := e.El
		if el.Opening == nil || !Marked(el.Opening.Name) || hasAttr(el, AttrSrc) {
			continue
		}
		at := el.Opening.NameEnd
		if at <= el.Position.Offset || at > len(src) {
			continue
		}
		text := " " + AttrSrc + `="` + escape.HTMLAttr(Location(rel, el.Position)) + `"`
		if d := e.DynValue(); d != "" && !hasAttr(el, AttrDyn) {
			text += " " + AttrDyn + `="` + d + `"`
		}
		list = append(list, ins{at, text})
	}
	if len(list) == 0 {
		return src
	}
	sort.Slice(list, func(i, j int) bool { return list[i].at < list[j].at })
	var b strings.Builder
	b.Grow(len(src) + len(list)*48)
	last := 0
	for _, x := range list {
		b.WriteString(src[last:x.at])
		b.WriteString(x.text)
		last = x.at
	}
	b.WriteString(src[last:])
	return b.String()
}
