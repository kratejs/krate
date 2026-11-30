// Package jsxedit inspects and edits a JSX element of a source file at a
// source location, the line:col that data-krate-src names (see jsxsrc).
// Edits splice the source text: everything outside the changed spans stays
// byte-identical, and the result is re-parsed before it is returned.
package jsxedit

import (
	"fmt"
	"sort"
	"strings"
	"unicode/utf8"

	"github.com/kratejs/krate/packages/compiler/ast"
	"github.com/kratejs/krate/packages/compiler/internal/diag"
	"github.com/kratejs/krate/packages/compiler/internal/jsxsrc"
	"github.com/kratejs/krate/packages/compiler/internal/lexer"
)

// Point is a position in a file: 1-based line, 1-based column in UTF-16
// units (as ast.Pos), and the byte offset.
type Point struct {
	Line   int `json:"line"`
	Col    int `json:"col"`
	Offset int `json:"offset"`
}

// Range is the span [Start, End) of a piece of source.
type Range struct {
	Start Point `json:"start"`
	End   Point `json:"end"`
}

// File is a parsed source file.
type File struct {
	Path   string
	Src    string
	Prog   *ast.Program
	tokens []lexer.Token
	starts []int // byte offset of each line
	els    []jsxsrc.Element
	stacks map[*ast.JSXElement][]any
}

// Parse parses src (the file path decides TS/JSX handling) with the Krate
// parser. A file with parse errors is refused: its offsets are not reliable.
func Parse(path, src string) (*File, error) {
	prog, errs := jsxsrc.Parse(path, src)
	if len(errs) > 0 {
		return nil, parseError(path, errs)
	}
	f := &File{Path: path, Src: src, Prog: prog, stacks: map[*ast.JSXElement][]any{}}
	f.starts = lineStarts(src)
	f.els = jsxsrc.Elements(prog)
	jsxsrc.Walk(prog, func(n any, stack []any) bool {
		if el, ok := n.(*ast.JSXElement); ok {
			f.stacks[el] = append([]any(nil), stack...)
		}
		return true
	})
	return f, nil
}

func parseError(path string, errs []error) error {
	msgs := make([]string, 0, len(errs))
	for i, e := range errs {
		if i == 3 {
			msgs = append(msgs, fmt.Sprintf("(%d more)", len(errs)-3))
			break
		}
		if d, ok := e.(diag.Diagnostic); ok {
			msgs = append(msgs, fmt.Sprintf("%d:%d: %s", d.Line, d.Col, d.Message))
			continue
		}
		msgs = append(msgs, e.Error())
	}
	return fmt.Errorf("%s does not parse with the Krate parser: %s", path, strings.Join(msgs, "; "))
}

// lineStarts returns the byte offset of each line, splitting at the line
// terminators the lexer counts (\r\n, \n, \r, U+2028, U+2029).
func lineStarts(src string) []int {
	starts := []int{0}
	for i := 0; i < len(src); {
		c := src[i]
		switch {
		case c == '\n':
			i++
			starts = append(starts, i)
		case c == '\r':
			i++
			if i < len(src) && src[i] == '\n' {
				i++
			}
			starts = append(starts, i)
		case c >= 0x80:
			r, n := utf8.DecodeRuneInString(src[i:])
			i += n
			if r == ' ' || r == ' ' {
				starts = append(starts, i)
			}
		default:
			i++
		}
	}
	return starts
}

// Point returns the line and column of a byte offset.
func (f *File) Point(off int) Point {
	if off < 0 {
		off = 0
	}
	if off > len(f.Src) {
		off = len(f.Src)
	}
	ln := sort.SearchInts(f.starts, off+1) - 1
	col := 1
	for _, r := range f.Src[f.starts[ln]:off] {
		if r >= 0x10000 {
			col += 2
		} else {
			col++
		}
	}
	return Point{Line: ln + 1, Col: col, Offset: off}
}

// Range returns the range of [start, end).
func (f *File) Range(start, end int) Range {
	return Range{Start: f.Point(start), End: f.Point(end)}
}

// lineStart is the offset of the start of the line holding off.
func (f *File) lineStart(off int) int {
	return f.starts[sort.SearchInts(f.starts, off+1)-1]
}

// lineEnd is the offset of the line terminator after off (or the end).
func (f *File) lineEnd(off int) int {
	for i := off; i < len(f.Src); i++ {
		if f.Src[i] == '\n' || f.Src[i] == '\r' {
			return i
		}
	}
	return len(f.Src)
}

// Element returns the JSX element whose opening `<` is at line:col.
func (f *File) Element(line, col int) (*ast.JSXElement, error) {
	var near []string
	for _, e := range f.els {
		p := e.El.Position
		if p.Line == line && p.Col == col {
			return e.El, nil
		}
		if p.Line == line {
			near = append(near, fmt.Sprintf("<%s> at %d:%d", e.El.Opening.Name, p.Line, p.Col))
		}
	}
	if len(near) > 0 {
		return nil, fmt.Errorf("no JSX element starts at %s:%d:%d; on that line: %s", f.Path, line, col, strings.Join(near, ", "))
	}
	return nil, fmt.Errorf("no JSX element starts at %s:%d:%d (give the line and column of the opening tag's `<`, as data-krate-src does)", f.Path, line, col)
}

// elementAtOffset returns the element starting at byte offset off.
func (f *File) elementAtOffset(off int) *ast.JSXElement {
	for _, e := range f.els {
		if e.El.Position.Offset == off {
			return e.El
		}
	}
	return nil
}

// dyn returns the data-krate-dyn tokens of el.
func (f *File) dyn(el *ast.JSXElement) []string {
	for _, e := range f.els {
		if e.El == el {
			return e.Dyn
		}
	}
	return nil
}

// parent returns the element or fragment el is a direct child of, and the
// index of el among its children; ok is false when el is part of an
// expression instead (a component's return value, a .map callback, a
// conditional branch, an attribute value).
func (f *File) parent(el *ast.JSXElement) (children []ast.JSXChild, owner ast.Node, index int, ok bool) {
	stack := f.stacks[el]
	if len(stack) == 0 {
		return nil, nil, -1, false
	}
	switch p := stack[len(stack)-1].(type) {
	case *ast.JSXElementChild:
		if len(stack) < 2 {
			return nil, nil, -1, false
		}
		switch o := stack[len(stack)-2].(type) {
		case *ast.JSXElement:
			children, owner = o.Children, o
		case *ast.JSXFragment:
			children, owner = o.Children, o
		default:
			return nil, nil, -1, false
		}
		for i, c := range children {
			if c == p {
				return children, owner, i, true
			}
		}
	}
	return nil, nil, -1, false
}

// context reports whether el sits inside a .map callback or a conditional
// branch, and the component function that encloses it.
func (f *File) context(el *ast.JSXElement) (inMap, inCond bool, comp *Component) {
	stack := f.stacks[el]
	for i, n := range stack {
		switch v := n.(type) {
		case *ast.CallExpr:
			if fn := jsxsrc.MapCallback(v); fn != nil && i+1 < len(stack) && within(stack[i+1:], fn) {
				inMap = true
			}
		case *ast.ConditionalExpr:
			if i+1 < len(stack) && stack[i+1] != v.Test && !within(stack[i+1:i+2], v.Test) {
				inCond = true
			}
		case *ast.BinaryExpr:
			if (v.Op == "&&" || v.Op == "||" || v.Op == "??") && i+1 < len(stack) && !within(stack[i+1:i+2], v.Left) {
				inCond = true
			}
		}
	}
	comp = f.enclosingComponent(stack)
	return inMap, inCond, comp
}

// within reports whether target is one of the nodes of stack.
func within(stack []any, target any) bool {
	for _, n := range stack {
		if n == target {
			return true
		}
	}
	return false
}

// Component describes the component function that encloses an element.
type Component struct {
	Name     string `json:"name"`
	Exported bool   `json:"exported"`
	Default  bool   `json:"default,omitempty"`
	File     string `json:"file"`
	Range    Range  `json:"range"`
}

func (f *File) enclosingComponent(stack []any) *Component {
	for i := len(stack) - 1; i >= 0; i-- {
		name, pos := "", -1
		switch v := stack[i].(type) {
		case *ast.FnDecl:
			name, pos = v.Name, v.Position.Offset
		case *ast.VarDecl:
			if _, ok := v.Init.(*ast.ArrowFn); ok {
				name = v.Name
				if i > 0 {
					if vs, ok := stack[i-1].(*ast.VarStmt); ok {
						pos = vs.Position.Offset
					}
				}
			}
		}
		if name == "" || name[0] < 'A' || name[0] > 'Z' {
			continue
		}
		c := &Component{Name: name, File: f.Path}
		end := len(f.Src)
		for j := i - 1; j >= 0; j-- {
			if ex, ok := stack[j].(*ast.ExportStmt); ok {
				c.Exported, c.Default = true, ex.Default
				pos = ex.Position.Offset
			}
		}
		if !c.Exported {
			c.Exported, c.Default = f.exportsName(name)
		}
		if top := f.topStmtEnd(pos); top > 0 {
			end = top
		}
		if pos >= 0 {
			c.Range = f.Range(pos, end)
		}
		return c
	}
	return nil
}

// exportsName reports whether a later `export { name }` or `export default
// name` exports a local binding.
func (f *File) exportsName(name string) (exported, def bool) {
	for _, st := range f.Prog.Body {
		ex, ok := st.(*ast.ExportStmt)
		if !ok || ex.ReexportSource != "" {
			continue
		}
		if ex.Default && ex.Local == name {
			return true, true
		}
		if id, ok := ex.Declaration.(*ast.ExprStmt); ok && ex.Default {
			if v, ok := id.Expression.(*ast.Identifier); ok && v.Name == name {
				return true, true
			}
		}
		for _, n := range ex.Named {
			if n.Local == name {
				return true, n.Remote == "default"
			}
		}
	}
	return false, false
}

// topStmtEnd returns the end of the top-level statement that starts at
// offset pos: the start of the next one, trimmed of trailing whitespace.
func (f *File) topStmtEnd(pos int) int {
	if pos < 0 {
		return -1
	}
	next := len(f.Src)
	for _, st := range f.Prog.Body {
		if o := st.Pos().Offset; o > pos && o < next {
			next = o
		}
	}
	return len(strings.TrimRight(f.Src[:next], " \t\r\n"))
}

// lexTokens returns the tokens of the file.
func (f *File) lexTokens() []lexer.Token {
	if f.tokens == nil {
		f.tokens = lexer.ForFile(f.Path, f.Src).Tokenize()
	}
	return f.tokens
}

// isCRLF reports whether the file's lines end with \r\n.
func (f *File) isCRLF() bool { return strings.Contains(f.Src, "\r\n") }

// eol is the file's line terminator.
func (f *File) eol() string {
	if f.isCRLF() {
		return "\r\n"
	}
	return "\n"
}

// indentOf returns the whitespace that starts the line holding off.
func (f *File) indentOf(off int) string {
	ls := f.lineStart(off)
	i := ls
	for i < len(f.Src) && (f.Src[i] == ' ' || f.Src[i] == '\t') {
		i++
	}
	return f.Src[ls:i]
}

// startsLine reports whether only whitespace precedes off on its line.
func (f *File) startsLine(off int) bool {
	return strings.TrimLeft(f.Src[f.lineStart(off):off], " \t") == ""
}

// endsLine reports whether only whitespace follows end on its line.
func (f *File) endsLine(end int) bool {
	return strings.TrimRight(f.Src[end:f.lineEnd(end)], " \t") == ""
}

// indentUnit guesses the file's indentation step (two spaces by default).
func (f *File) indentUnit() string {
	counts := map[string]int{}
	prev := ""
	for i := range f.starts {
		ind := f.indentOf(f.starts[i])
		if strings.HasPrefix(ind, prev) && len(ind) > len(prev) {
			counts[ind[len(prev):]]++
		}
		prev = ind
	}
	best, n := "  ", 0
	for k, v := range counts {
		if v > n || v == n && k < best {
			best, n = k, v
		}
	}
	return best
}
