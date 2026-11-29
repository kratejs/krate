package jsxedit

import (
	"strings"

	"github.com/kratejs/krate/packages/compiler/ast"
	"github.com/kratejs/krate/packages/compiler/internal/escape"
	"github.com/kratejs/krate/packages/compiler/internal/jsxsrc"
	"github.com/kratejs/krate/packages/compiler/internal/lexer"
)

// Attribute kinds.
const (
	AttrString     = "string"
	AttrExpression = "expression"
	AttrSpread     = "spread"
	AttrBoolean    = "boolean"
)

// Attr is one attribute of an opening tag.
type Attr struct {
	Name string `json:"name,omitempty"`
	Kind string `json:"kind"`
	// Text is the attribute's source; Value is a string attribute's value
	// (entities decoded) and Expression the source of an expression value.
	Text       string `json:"text"`
	Value      string `json:"value,omitempty"`
	Expression string `json:"expression,omitempty"`
	Range      Range  `json:"range"`

	attr       *ast.JSXAttr
	valueStart int // offset of the value (after `=`), -1 for none
}

// ClassInfo describes the className (or class) attribute.
type ClassInfo struct {
	Attribute string `json:"attribute"`
	// Kind is "string" (a literal, editable with setClass), "template" (a
	// template literal: Tokens are its static whole words) or "call" (a
	// cn/clsx/cx/classnames/twMerge call: Tokens are its string arguments).
	Kind     string   `json:"kind"`
	Call     string   `json:"call,omitempty"`
	Tokens   []string `json:"tokens"`
	Editable bool     `json:"editable"`
}

// StyleEntry is one property of a literal style object.
type StyleEntry struct {
	Name string `json:"name"`
	// Value is a string value; Expression the source of any other value.
	Value      string `json:"value,omitempty"`
	Expression string `json:"expression,omitempty"`
	Text       string `json:"text"`
	Range      Range  `json:"range"`
}

// StyleInfo describes a style={{...}} object literal.
type StyleInfo struct {
	Entries  []StyleEntry `json:"entries"`
	Editable bool         `json:"editable"`
}

// Child is one child of an element.
type Child struct {
	Index int    `json:"index"`
	Kind  string `json:"kind"` // element, fragment, text or expression
	Tag   string `json:"tag,omitempty"`
	// Text is the trimmed text (entities decoded) of a text child, or the
	// source of an expression or element child.
	Text  string `json:"text"`
	Range Range  `json:"range"`
	Loc   Point  `json:"loc"`
}

// Import is one import declaration of the file.
type Import struct {
	From      string       `json:"from"`
	Default   string       `json:"default,omitempty"`
	Namespace string       `json:"namespace,omitempty"`
	Names     []ImportName `json:"names,omitempty"`
	Range     Range        `json:"range"`
}

// ImportName is one named import.
type ImportName struct {
	Name  string `json:"name"`
	Local string `json:"local,omitempty"`
}

// Inspection is what jsx_inspect returns.
type Inspection struct {
	File        string       `json:"file"`
	Tag         string       `json:"tag"`
	Intrinsic   bool         `json:"intrinsic"`
	SelfClosing bool         `json:"selfClosing"`
	Range       Range        `json:"range"`
	Opening     Range        `json:"openingRange"`
	Attributes  []Attr       `json:"attributes"`
	ClassName   *ClassInfo   `json:"className,omitempty"`
	Style       *StyleInfo   `json:"style,omitempty"`
	Children    []Child      `json:"children"`
	InMap       bool         `json:"inMap"`
	InCond      bool         `json:"inConditional"`
	Dyn         []string     `json:"dyn,omitempty"`
	Movable     bool         `json:"movable"`
	Component   *Component   `json:"component,omitempty"`
	Imports     []Import     `json:"imports"`
	Source      string       `json:"source"`
	Parent      *ParentInfo  `json:"parent,omitempty"`
	Siblings    []SiblingRef `json:"siblings,omitempty"`
}

// ParentInfo names the element or fragment an element is a child of.
type ParentInfo struct {
	Tag   string `json:"tag"` // "" for a fragment
	Loc   Point  `json:"loc"`
	Index int    `json:"index"`
}

// SiblingRef is a sibling element a move can target.
type SiblingRef struct {
	Tag string `json:"tag"`
	Loc Point  `json:"loc"`
}

// Inspect describes the element whose opening tag starts at line:col.
func Inspect(f *File, line, col int) (*Inspection, error) {
	el, err := f.Element(line, col)
	if err != nil {
		return nil, err
	}
	return f.inspect(el), nil
}

func (f *File) inspect(el *ast.JSXElement) *Inspection {
	in := &Inspection{
		File:        f.Path,
		Tag:         el.Opening.Name,
		Intrinsic:   jsxsrc.IsIntrinsic(el.Opening.Name),
		SelfClosing: el.Opening.SelfClosing,
		Range:       f.Range(el.Position.Offset, el.End),
		Opening:     f.Range(el.Position.Offset, el.Opening.End),
		Attributes:  f.attrs(el),
		Source:      f.Src[el.Position.Offset:el.End],
		Dyn:         f.dyn(el),
	}
	in.ClassName = f.classInfo(in.Attributes)
	in.Style = f.styleInfo(in.Attributes)
	in.Children = f.children(el)
	in.InMap, in.InCond, in.Component = f.context(el)
	in.Imports = f.imports()
	if children, owner, idx, ok := f.parent(el); ok {
		in.Movable = !in.InMap
		p := &ParentInfo{Index: idx}
		switch o := owner.(type) {
		case *ast.JSXElement:
			p.Tag, p.Loc = o.Opening.Name, f.Point(o.Position.Offset)
		case *ast.JSXFragment:
			p.Loc = f.Point(o.Position.Offset)
		}
		in.Parent = p
		for _, c := range children {
			if ec, ok := c.(*ast.JSXElementChild); ok && ec.Element != el {
				in.Siblings = append(in.Siblings, SiblingRef{Tag: ec.Element.Opening.Name, Loc: f.Point(ec.Element.Position.Offset)})
			}
		}
	}
	return in
}

// attrs describes the attributes of el's opening tag.
func (f *File) attrs(el *ast.JSXElement) []Attr {
	var out []Attr
	for _, a := range el.Opening.Attributes {
		if a == nil || a.End <= a.Position.Offset {
			continue
		}
		text := f.Src[a.Position.Offset:a.End]
		at := Attr{Name: a.Name, Text: text, Range: f.Range(a.Position.Offset, a.End), attr: a, valueStart: -1}
		switch {
		case a.Spread:
			at.Kind = AttrSpread
			at.Expression = strings.TrimSpace(strings.TrimSuffix(strings.TrimPrefix(strings.TrimSpace(text[1:]), "..."), "}"))
		default:
			eq := attrEq(text)
			if eq < 0 {
				at.Kind = AttrBoolean
				break
			}
			at.valueStart = a.Position.Offset + eq + 1
			raw := strings.TrimSpace(text[eq+1:])
			if strings.HasPrefix(raw, `"`) || strings.HasPrefix(raw, `'`) {
				at.Kind = AttrString
				if lit, ok := a.Value.(*ast.Literal); ok {
					at.Value = lit.Value
				}
				break
			}
			at.Kind = AttrExpression
			if strings.HasPrefix(raw, "{") && strings.HasSuffix(raw, "}") {
				raw = strings.TrimSpace(raw[1 : len(raw)-1])
			}
			at.Expression = raw
		}
		out = append(out, at)
	}
	return out
}

// attrEq is the index of the `=` after the attribute name in text, or -1.
func attrEq(text string) int {
	for i := 0; i < len(text); i++ {
		c := text[i]
		switch {
		case c == '=':
			return i
		case c == ' ' || c == '\t' || c == '\n' || c == '\r':
			rest := strings.TrimLeft(text[i:], " \t\r\n")
			if strings.HasPrefix(rest, "=") {
				return len(text) - len(rest)
			}
			return -1
		}
	}
	return -1
}

func findAttr(attrs []Attr, names ...string) *Attr {
	for i := range attrs {
		for _, n := range names {
			if attrs[i].Kind != AttrSpread && attrs[i].Name == n {
				return &attrs[i]
			}
		}
	}
	return nil
}

// classCalls are the class name helpers whose string arguments are read.
var classCalls = map[string]bool{"cn": true, "clsx": true, "cx": true, "classnames": true, "classNames": true, "twMerge": true, "twJoin": true}

func (f *File) classInfo(attrs []Attr) *ClassInfo {
	a := findAttr(attrs, "className", "class")
	if a == nil {
		return nil
	}
	ci := &ClassInfo{Attribute: a.Name, Tokens: []string{}}
	switch a.Kind {
	case AttrString:
		ci.Kind, ci.Tokens, ci.Editable = "string", strings.Fields(a.Value), true
		return ci
	case AttrBoolean, AttrSpread:
		return nil
	}
	switch v := a.attr.Value.(type) {
	case *ast.Literal:
		if v.Kind == ast.StringLit {
			ci.Kind, ci.Tokens, ci.Editable = "string", strings.Fields(escape.UnescapeJSString(v.Value)), true
			return ci
		}
	case *ast.TemplateExpr:
		ci.Kind = "template"
		for i, raw := range v.Raw {
			words := strings.Fields(raw)
			for j, w := range words {
				// A word touching an interpolation is only part of a class.
				if j == 0 && i > 0 && !startsSpace(raw) || j == len(words)-1 && i < len(v.Parts) && !endsSpace(raw) {
					continue
				}
				ci.Tokens = append(ci.Tokens, w)
			}
		}
		return ci
	case *ast.CallExpr:
		if id, ok := v.Callee.(*ast.Identifier); ok && classCalls[id.Name] {
			ci.Kind, ci.Call = "call", id.Name
			for _, arg := range v.Args {
				if lit, ok := arg.(*ast.Literal); ok && lit.Kind == ast.StringLit {
					ci.Tokens = append(ci.Tokens, strings.Fields(escape.UnescapeJSString(lit.Value))...)
				}
			}
			return ci
		}
	}
	ci.Kind = "expression"
	return ci
}

func startsSpace(s string) bool { return s != "" && strings.TrimLeft(s, " \t\r\n") != s }
func endsSpace(s string) bool   { return s != "" && strings.TrimRight(s, " \t\r\n") != s }

// objEntry is one property of an object literal, by source offsets.
type objEntry struct {
	key        string
	spread     bool
	start, end int // the whole property
	valStart   int
	valEnd     int
}

// objLiteral is an object literal's source span and properties.
type objLiteral struct {
	open, close int // offsets of `{` and `}`
	entries     []objEntry
	trailing    bool // a comma follows the last property
}

// parseObject reads the object literal whose `{` is at offset open.
func (f *File) parseObject(open, limit int) (*objLiteral, bool) {
	toks := lexer.New(f.Src[open:limit]).Tokenize()
	if len(toks) == 0 || toks[0].Kind != lexer.LBRACE {
		return nil, false
	}
	obj := &objLiteral{open: open}
	depth := 0
	var cur *objEntry
	sawColon := false
	finish := func(at int) {
		if cur != nil {
			cur.end = at
			if cur.valEnd == 0 {
				cur.valEnd = at
			}
			obj.entries = append(obj.entries, *cur)
			cur = nil
		}
	}
	lastSig := -1
	for i, t := range toks {
		if t.Kind == lexer.EOF {
			break
		}
		off, end := open+t.Offset, open+t.End
		switch t.Kind {
		case lexer.LBRACE, lexer.LPAREN, lexer.LBRACKET, lexer.TEMPLATE_START:
			depth++
			if depth == 1 {
				continue
			}
		case lexer.RBRACE, lexer.RPAREN, lexer.RBRACKET, lexer.TEMPLATE_END:
			depth--
			if depth == 0 {
				if cur != nil {
					cur.valEnd = open + toks[lastSig].End
				}
				finish(open + toks[lastSig].End)
				obj.close = off
				obj.trailing = lastSig >= 0 && toks[lastSig].Kind == lexer.COMMA
				return obj, true
			}
		}
		if depth == 1 {
			switch {
			case t.Kind == lexer.COMMA:
				if cur != nil {
					cur.valEnd = open + toks[lastSig].End
				}
				finish(open + toks[lastSig].End)
				sawColon = false
				lastSig = i
				continue
			case cur == nil && t.Kind == lexer.SPREAD:
				cur = &objEntry{spread: true, start: off, valStart: end}
			case cur == nil:
				key := t.Value
				if t.Kind == lexer.String {
					key = escape.UnescapeJSString(strings.Trim(key, `"'`))
				}
				cur = &objEntry{key: key, start: off, valStart: off}
			case t.Kind == lexer.COLON && !sawColon:
				sawColon = true
				if i+1 < len(toks) {
					cur.valStart = open + toks[i+1].Offset
				}
			}
		}
		_ = end
		lastSig = i
	}
	return nil, false
}

func (f *File) styleInfo(attrs []Attr) *StyleInfo {
	a := findAttr(attrs, "style")
	if a == nil {
		return nil
	}
	obj := f.styleObject(a)
	if obj == nil {
		return &StyleInfo{Entries: []StyleEntry{}}
	}
	si := &StyleInfo{Entries: []StyleEntry{}, Editable: true}
	for _, e := range obj.entries {
		if e.spread {
			continue
		}
		se := StyleEntry{Name: e.key, Text: f.Src[e.start:e.end], Range: f.Range(e.start, e.end)}
		val := strings.TrimSpace(f.Src[e.valStart:e.valEnd])
		if s, ok := jsStringValue(val); ok {
			se.Value = s
		} else {
			se.Expression = val
		}
		si.Entries = append(si.Entries, se)
	}
	return si
}

// styleObject returns the object literal of a style={{...}} attribute.
func (f *File) styleObject(a *Attr) *objLiteral {
	if a.Kind != AttrExpression {
		return nil
	}
	if _, ok := a.attr.Value.(*ast.ObjectExpr); !ok {
		return nil
	}
	i := a.valueStart
	for i < a.attr.End && f.Src[i] != '{' {
		i++
	}
	i++ // the expression container's brace
	for i < a.attr.End && f.Src[i] != '{' {
		i++
	}
	if i >= a.attr.End {
		return nil
	}
	obj, ok := f.parseObject(i, a.attr.End)
	if !ok {
		return nil
	}
	return obj
}

// jsStringValue decodes a plain JS string literal ('...' or "...", or a
// template literal without interpolations).
func jsStringValue(s string) (string, bool) {
	if len(s) < 2 {
		return "", false
	}
	q := s[0]
	if (q != '"' && q != '\'' && q != '`') || s[len(s)-1] != q {
		return "", false
	}
	inner := s[1 : len(s)-1]
	if q == '`' && strings.Contains(inner, "${") {
		return "", false
	}
	for i := 0; i < len(inner); i++ {
		if inner[i] == '\\' {
			i++
			continue
		}
		if inner[i] == q {
			return "", false
		}
	}
	return escape.UnescapeJSString(inner), true
}

// children lists el's children.
func (f *File) children(el *ast.JSXElement) []Child {
	out := []Child{}
	for _, c := range el.Children {
		ch := Child{Index: len(out)}
		var start, end int
		switch v := c.(type) {
		case *ast.JSXText:
			ch.Kind, ch.Text = "text", strings.TrimSpace(v.Value)
			start, end = v.Start, v.End
			raw := f.Src[start:end]
			start += len(raw) - len(strings.TrimLeft(raw, " \t\r\n"))
			end -= len(raw) - len(strings.TrimRight(raw, " \t\r\n"))
			if end < start {
				end = start
			}
		case *ast.JSXExprContainer:
			ch.Kind = "expression"
			start, end = v.Start, v.End
			ch.Text = strings.TrimSpace(f.Src[start:end])
		case *ast.JSXElementChild:
			ch.Kind, ch.Tag = "element", v.Element.Opening.Name
			start, end = v.Element.Position.Offset, v.Element.End
			ch.Text = f.Src[start:end]
		case *ast.JSXFragmentChild:
			ch.Kind = "fragment"
			start, end = v.Fragment.Position.Offset, v.Fragment.End
			ch.Text = f.Src[start:end]
		default:
			continue
		}
		ch.Range = f.Range(start, end)
		ch.Loc = ch.Range.Start
		out = append(out, ch)
	}
	return out
}

// imports lists the file's import declarations.
func (f *File) imports() []Import {
	out := []Import{}
	for _, st := range f.Prog.Body {
		im, ok := st.(*ast.ImportStmt)
		if !ok {
			continue
		}
		start, end := f.importSpan(im)
		imp := Import{From: importSource(im), Default: im.Default, Namespace: im.Namespace, Range: f.Range(start, end)}
		for _, n := range im.Named {
			in := ImportName{Name: n.Remote}
			if in.Name == "" {
				in.Name = n.Local
			}
			if n.Local != in.Name {
				in.Local = n.Local
			}
			imp.Names = append(imp.Names, in)
		}
		out = append(out, imp)
	}
	return out
}

// importSpan returns the source span of an import declaration: up to its
// source string and an optional semicolon.
func (f *File) importSpan(im *ast.ImportStmt) (int, int) {
	start := im.Position.Offset
	toks := f.lexTokens()
	for i, t := range toks {
		if t.Offset < start || t.Kind != lexer.String {
			continue
		}
		if strings.Trim(t.Value, "\"'`") != importSource(im) {
			continue
		}
		end := t.End
		// An import attributes clause: with { type: "json" }.
		j := i + 1
		if j < len(toks) && (toks[j].Value == "with" || toks[j].Value == "assert") {
			for j < len(toks) && toks[j].Kind != lexer.RBRACE && toks[j].Kind != lexer.EOF {
				j++
			}
			if j < len(toks) && toks[j].Kind == lexer.RBRACE {
				end = toks[j].End
				j++
			}
		}
		if j < len(toks) && toks[j].Kind == lexer.SEMI {
			end = toks[j].End
		}
		return start, end
	}
	return start, f.lineEnd(start)
}

// importSource is the module specifier of an import, without its quotes.
func importSource(im *ast.ImportStmt) string {
	return strings.Trim(im.Source, "\"'`")
}
