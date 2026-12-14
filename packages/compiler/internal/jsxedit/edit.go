package jsxedit

import (
	"encoding/json"
	"fmt"
	"path"
	"sort"
	"strings"

	"github.com/kratejs/krate/packages/compiler/ast"
	"github.com/kratejs/krate/packages/compiler/internal/jsxsrc"
	"github.com/kratejs/krate/packages/compiler/internal/lexer"
)

// Op is one edit of jsx_edit. Kind selects the operation; the other fields
// are its arguments (see the tool schema).
type Op struct {
	Op string `json:"op"`

	Name  string     `json:"name,omitempty"`
	Value *AttrValue `json:"value,omitempty"`

	Add    []string          `json:"add,omitempty"`
	Remove []string          `json:"remove,omitempty"`
	Set    map[string]string `json:"set,omitempty"`

	Index *int   `json:"index,omitempty"`
	Text  string `json:"text,omitempty"`

	Before *Loc `json:"before,omitempty"`
	After  *Loc `json:"after,omitempty"`

	Position string       `json:"position,omitempty"`
	JSX      string       `json:"jsx,omitempty"`
	Imports  []ImportSpec `json:"imports,omitempty"`

	Path string `json:"path,omitempty"`
}

// AttrValue is the value of setAttr: a string or an expression source.
type AttrValue struct {
	String     *string `json:"string,omitempty"`
	Expression *string `json:"expression,omitempty"`
}

// Loc is a source location (the `<` of an element's opening tag).
type Loc struct {
	Line int `json:"line"`
	Col  int `json:"col"`
}

// ImportSpec is an import an inserted snippet needs.
type ImportSpec struct {
	From    string   `json:"from"`
	Names   []string `json:"names,omitempty"`
	Default string   `json:"default,omitempty"`
}

// DecodeOps reads the ops argument of jsx_edit.
func DecodeOps(raw any) ([]Op, error) {
	data, err := json.Marshal(raw)
	if err != nil {
		return nil, err
	}
	var ops []Op
	if err := json.Unmarshal(data, &ops); err != nil {
		return nil, fmt.Errorf("ops: %v", err)
	}
	if len(ops) == 0 {
		return nil, fmt.Errorf("provide ops (a non-empty array)")
	}
	return ops, nil
}

// Result is the outcome of Edit: the new text of every file it changes.
type Result struct {
	// Files maps a project-relative path to its new content; Created marks
	// the files that did not exist.
	Files   map[string]string
	Created map[string]bool
	Order   []string
	// Loc is where the element starts after the edit ("" when removed).
	Loc *Point
}

// Env gives Edit what it needs beyond the file: whether a path exists (for
// extractComponent) and the extension-less import path rules.
type Env struct {
	Exists func(rel string) bool
}

// splice replaces [start, end) with text.
type splice struct {
	start, end int
	text       string
}

// editor holds the file text while ops run.
type editor struct {
	path  string
	src   string
	log   []splice // applied splices, in order, for mapping offsets
	extra map[string]string
	order []string
	env   Env
}

// mapOffset maps an offset of the original text to the current text.
func (e *editor) mapOffset(off int) (int, bool) {
	for _, s := range e.log {
		switch {
		case off >= s.end && !(s.start == s.end && off == s.start):
			off += len(s.text) - (s.end - s.start)
		case off >= s.start && off < s.end:
			return 0, false
		}
	}
	return off, true
}

// apply applies splices (non-overlapping, offsets of the current text).
func (e *editor) apply(list ...splice) {
	sort.SliceStable(list, func(i, j int) bool { return list[i].start > list[j].start })
	for _, s := range list {
		e.src = e.src[:s.start] + s.text + e.src[s.end:]
	}
	// Record them in ascending order for mapOffset.
	for i := len(list) - 1; i >= 0; i-- {
		e.log = append(e.log, list[i])
	}
}

// Edit applies ops, in order and all or nothing, to the element of the file
// path (content src) whose opening tag starts at line:col.
func Edit(path, src string, line, col int, ops []Op, env Env) (*Result, error) {
	f, err := Parse(path, src)
	if err != nil {
		return nil, err
	}
	el, err := f.Element(line, col)
	if err != nil {
		return nil, err
	}
	e := &editor{path: path, src: src, extra: map[string]string{}, env: env}
	// Locations in ops refer to the file as given: resolve them first.
	targets := map[int]int{}
	for i, op := range ops {
		for _, l := range []*Loc{op.Before, op.After} {
			if l == nil {
				continue
			}
			t, err := f.Element(l.Line, l.Col)
			if err != nil {
				return nil, fmt.Errorf("ops[%d] (%s): %v", i, op.Op, err)
			}
			targets[i] = t.Position.Offset
		}
	}
	cur := el.Position.Offset
	removed := false
	for i, op := range ops {
		if removed {
			return nil, fmt.Errorf("ops[%d] (%s): the element was removed by an earlier op", i, op.Op)
		}
		f, err := Parse(path, e.src)
		if err != nil {
			return nil, fmt.Errorf("ops[%d] (%s): %v", i, op.Op, err)
		}
		el := f.elementAtOffset(cur)
		if el == nil {
			return nil, fmt.Errorf("ops[%d] (%s): lost track of the element after the earlier ops", i, op.Op)
		}
		target := -1
		if t, ok := targets[i]; ok {
			if target, ok = e.mapOffset(t); !ok {
				return nil, fmt.Errorf("ops[%d] (%s): the target element was changed by an earlier op", i, op.Op)
			}
		}
		next, err := e.run(f, el, op, target)
		if err != nil {
			return nil, fmt.Errorf("ops[%d] (%s): %v", i, op.Op, err)
		}
		if next < 0 {
			removed = true
		}
		cur = next
	}
	if _, err := Parse(path, e.src); err != nil {
		return nil, fmt.Errorf("refusing the edit: the result would not parse: %v", err)
	}
	res := &Result{Files: map[string]string{path: e.src}, Created: map[string]bool{}, Order: []string{path}}
	for _, p := range e.order {
		res.Files[p] = e.extra[p]
		res.Created[p] = true
		res.Order = append(res.Order, p)
	}
	if !removed {
		if nf, err := Parse(path, e.src); err == nil {
			p := nf.Point(cur)
			res.Loc = &p
		}
	}
	return res, nil
}

// run applies one op and returns the element's new offset (-1: removed).
func (e *editor) run(f *File, el *ast.JSXElement, op Op, target int) (int, error) {
	start := el.Position.Offset
	switch op.Op {
	case "setAttr":
		return start, e.setAttr(f, el, op)
	case "removeAttr":
		return start, e.removeAttr(f, el, op.Name)
	case "setClass":
		return start, e.setClass(f, el, op)
	case "setStyle":
		return start, e.setStyle(f, el, op)
	case "setText":
		return start, e.setText(f, el, op)
	case "move":
		return e.move(f, el, op, target)
	case "remove":
		if err := e.remove(f, el); err != nil {
			return 0, err
		}
		return -1, nil
	case "insert":
		return e.insert(f, el, op, target)
	case "extractComponent":
		return e.extract(f, el, op)
	case "":
		return 0, fmt.Errorf("missing op")
	}
	return 0, fmt.Errorf("unknown op %q (want setAttr, removeAttr, setClass, setStyle, setText, move, remove, insert or extractComponent)", op.Op)
}

// attrInsertAt returns where a new attribute goes and the text before it: at
// the end of the attributes, on its own line when the last one is.
func (f *File) attrInsertAt(el *ast.JSXElement) (int, string) {
	attrs := el.Opening.Attributes
	if len(attrs) == 0 {
		return el.Opening.NameEnd, " "
	}
	last := attrs[len(attrs)-1]
	if f.startsLine(last.Position.Offset) && f.Point(last.Position.Offset).Line != f.Point(el.Position.Offset).Line {
		return last.End, f.eol() + f.indentOf(last.Position.Offset)
	}
	return last.End, " "
}

// jsxAttrText formats name=value for a string value.
func jsxAttrText(name, value string) string {
	if !strings.ContainsAny(value, "\"&\n\r{}<>") {
		return name + `="` + value + `"`
	}
	return name + "={" + jsQuote(value) + "}"
}

// jsQuote quotes s as a double-quoted JS string.
func jsQuote(s string) string {
	var b strings.Builder
	b.WriteByte('"')
	for _, r := range s {
		switch r {
		case '\\':
			b.WriteString(`\\`)
		case '"':
			b.WriteString(`\"`)
		case '\n':
			b.WriteString(`\n`)
		case '\r':
			b.WriteString(`\r`)
		case '\t':
			b.WriteString(`\t`)
		case ' ':
			b.WriteString(` `)
		case ' ':
			b.WriteString(` `)
		default:
			b.WriteRune(r)
		}
	}
	b.WriteByte('"')
	return b.String()
}

// validName reports whether name is a JSX attribute name.
func validName(name string) bool {
	if name == "" {
		return false
	}
	for i, r := range name {
		ok := r == '_' || r == '$' || r >= 'a' && r <= 'z' || r >= 'A' && r <= 'Z' || i > 0 && (r >= '0' && r <= '9' || r == '-' || r == ':')
		if !ok {
			return false
		}
	}
	return true
}

// checkExpression reports whether src is one JS expression.
func checkExpression(src string) error {
	if strings.TrimSpace(src) == "" {
		return fmt.Errorf("the expression is empty")
	}
	if _, errs := jsxsrc.Parse("x.tsx", "const __krate_x = <x a={"+src+"} />;\n"); len(errs) > 0 {
		return fmt.Errorf("%q is not a valid expression: %v", src, errs[0])
	}
	return nil
}

func (e *editor) setAttr(f *File, el *ast.JSXElement, op Op) error {
	if !validName(op.Name) {
		return fmt.Errorf("give name, a JSX attribute name")
	}
	if op.Value == nil || (op.Value.String == nil) == (op.Value.Expression == nil) {
		return fmt.Errorf("give value as {\"string\": ...} or {\"expression\": ...}")
	}
	var text string
	if op.Value.String != nil {
		text = jsxAttrText(op.Name, *op.Value.String)
	} else {
		if err := checkExpression(*op.Value.Expression); err != nil {
			return err
		}
		text = op.Name + "={" + strings.TrimSpace(*op.Value.Expression) + "}"
	}
	if a := findAttr(f.attrs(el), op.Name); a != nil {
		e.apply(splice{a.attr.Position.Offset, a.attr.End, text})
		return nil
	}
	at, sep := f.attrInsertAt(el)
	e.apply(splice{at, at, sep + text})
	return nil
}

func (e *editor) removeAttr(f *File, el *ast.JSXElement, name string) error {
	if name == "" {
		return fmt.Errorf("give name")
	}
	attrs := el.Opening.Attributes
	for i, a := range attrs {
		if a == nil || a.Spread || a.Name != name {
			continue
		}
		from := el.Opening.NameEnd
		if i > 0 {
			from = attrs[i-1].End
		}
		e.apply(splice{from, a.End, ""})
		return nil
	}
	return fmt.Errorf("<%s> has no %s attribute", el.Opening.Name, name)
}

func (e *editor) setClass(f *File, el *ast.JSXElement, op Op) error {
	if len(op.Add) == 0 && len(op.Remove) == 0 {
		return fmt.Errorf("give add and/or remove (class names)")
	}
	attrs := f.attrs(el)
	ci := f.classInfo(attrs)
	if ci == nil {
		if len(op.Add) == 0 {
			return nil
		}
		name := "className"
		if el.Opening.Name != "" && jsxsrc.IsIntrinsic(el.Opening.Name) && f.usesClassAttr() {
			name = "class"
		}
		at, sep := f.attrInsertAt(el)
		e.apply(splice{at, at, sep + jsxAttrText(name, strings.Join(dedupe(op.Add), " "))})
		return nil
	}
	if !ci.Editable {
		return fmt.Errorf("%s is %s, not a string literal; edit it with setAttr", ci.Attribute, describeClass(ci))
	}
	a := findAttr(attrs, ci.Attribute)
	drop := map[string]bool{}
	for _, c := range op.Remove {
		for _, w := range strings.Fields(c) {
			drop[w] = true
		}
	}
	var tokens []string
	have := map[string]bool{}
	for _, t := range ci.Tokens {
		if !drop[t] && !have[t] {
			tokens = append(tokens, t)
			have[t] = true
		}
	}
	for _, c := range op.Add {
		for _, w := range strings.Fields(c) {
			if !have[w] {
				tokens = append(tokens, w)
				have[w] = true
			}
		}
	}
	e.apply(splice{a.attr.Position.Offset, a.attr.End, jsxAttrText(ci.Attribute, strings.Join(tokens, " "))})
	return nil
}

func describeClass(ci *ClassInfo) string {
	switch ci.Kind {
	case "template":
		return "a template literal"
	case "call":
		return "a " + ci.Call + "() call"
	}
	return "an expression"
}

// usesClassAttr reports whether the file writes class= rather than
// className= on its elements.
func (f *File) usesClassAttr() bool {
	class, className := 0, 0
	for _, x := range f.els {
		for _, a := range x.El.Opening.Attributes {
			switch {
			case a == nil || a.Spread:
			case a.Name == "class":
				class++
			case a.Name == "className":
				className++
			}
		}
	}
	return class > className
}

func dedupe(list []string) []string {
	var out []string
	seen := map[string]bool{}
	for _, c := range list {
		for _, w := range strings.Fields(c) {
			if !seen[w] {
				seen[w] = true
				out = append(out, w)
			}
		}
	}
	return out
}

// validCSSProp reports whether name is a camelCase (or custom --) style key.
func validCSSProp(name string) bool {
	if strings.HasPrefix(name, "--") {
		return len(name) > 2 && !strings.ContainsAny(name, " \t\n\"'{}:;")
	}
	for _, r := range name {
		if !(r >= 'a' && r <= 'z' || r >= 'A' && r <= 'Z' || r >= '0' && r <= '9') {
			return false
		}
	}
	return name != "" && name[0] >= 'a' && name[0] <= 'z'
}

func styleKey(name string) string {
	if strings.HasPrefix(name, "--") {
		return jsQuote(name)
	}
	return name
}

func (e *editor) setStyle(f *File, el *ast.JSXElement, op Op) error {
	if len(op.Set) == 0 && len(op.Remove) == 0 {
		return fmt.Errorf("give set (camelCase property: value) and/or remove")
	}
	keys := make([]string, 0, len(op.Set))
	for k := range op.Set {
		if !validCSSProp(k) {
			return fmt.Errorf("%q is not a camelCase style property (write backgroundColor, not background-color)", k)
		}
		keys = append(keys, k)
	}
	sort.Strings(keys)
	for _, k := range op.Remove {
		if !validCSSProp(k) {
			return fmt.Errorf("%q is not a camelCase style property", k)
		}
	}
	attrs := f.attrs(el)
	a := findAttr(attrs, "style")
	if a == nil {
		if len(keys) == 0 {
			return nil
		}
		var parts []string
		for _, k := range keys {
			parts = append(parts, styleKey(k)+": "+jsQuote(op.Set[k]))
		}
		at, sep := f.attrInsertAt(el)
		e.apply(splice{at, at, sep + "style={{ " + strings.Join(parts, ", ") + " }}"})
		return nil
	}
	obj := f.styleObject(a)
	if obj == nil {
		return fmt.Errorf("style is %s, not an object literal; edit it with setAttr", strings.TrimSpace(a.Text[strings.Index(a.Text, "=")+1:]))
	}
	drop := map[string]bool{}
	for _, k := range op.Remove {
		if !hasKey(op.Set, k) {
			drop[k] = true
		}
	}
	removing := false
	for _, en := range obj.entries {
		if !en.spread && drop[en.key] {
			removing = true
		}
	}
	done := map[string]bool{}
	setText := func(en objEntry) string {
		done[en.key] = true
		return f.Src[en.start:en.valStart] + jsQuote(op.Set[en.key])
	}
	var add []string
	addFor := func() {
		add = nil
		for _, k := range keys {
			if !done[k] {
				add = append(add, styleKey(k)+": "+jsQuote(op.Set[k]))
			}
		}
	}
	body := f.Src[obj.open+1 : obj.close]
	multiline := strings.ContainsAny(body, "\n\r")
	if removing {
		// Rebuild the object from the kept properties' own text.
		var parts []string
		ind := ""
		for _, en := range obj.entries {
			switch {
			case !en.spread && drop[en.key]:
				continue
			case !en.spread && hasKey(op.Set, en.key):
				parts = append(parts, setText(en))
			default:
				parts = append(parts, f.Src[en.start:en.end])
			}
			if ind == "" {
				ind = f.indentOf(en.start)
			}
		}
		addFor()
		parts = append(parts, add...)
		text := "{}"
		switch {
		case len(parts) == 0:
		case multiline:
			if ind == "" {
				ind = f.indentOf(obj.open) + f.indentUnit()
			}
			text = "{" + f.eol() + ind + strings.Join(parts, ","+f.eol()+ind)
			if obj.trailing {
				text += ","
			}
			text += f.eol() + f.indentOf(obj.close) + "}"
		default:
			text = "{ " + strings.Join(parts, ", ") + " }"
		}
		e.apply(splice{obj.open, obj.close + 1, text})
		return nil
	}
	var list []splice
	kept := 0
	for _, en := range obj.entries {
		kept++
		if !en.spread && hasKey(op.Set, en.key) {
			done[en.key] = true
			list = append(list, splice{en.valStart, en.valEnd, jsQuote(op.Set[en.key])})
		}
	}
	addFor()
	if len(add) > 0 {
		switch {
		case kept == 0:
			list = append(list, splice{obj.open + 1, obj.close, " " + strings.Join(add, ", ") + " "})
		case multiline:
			last := obj.entries[len(obj.entries)-1]
			ind := f.indentOf(last.start)
			text := ""
			for _, s := range add {
				text += "," + f.eol() + ind + s
			}
			at := last.end
			if obj.trailing {
				text = strings.TrimPrefix(text, ",") + ","
				at = f.commaAfter(last.end)
			}
			list = append(list, splice{at, at, text})
		default:
			last := obj.entries[len(obj.entries)-1]
			at, text := last.end, ", "+strings.Join(add, ", ")
			if obj.trailing {
				at, text = f.commaAfter(last.end), " "+strings.Join(add, ", ")+","
			}
			list = append(list, splice{at, at, text})
		}
	}
	if len(list) == 0 {
		return nil
	}
	e.apply(list...)
	return nil
}

func hasKey(m map[string]string, k string) bool { _, ok := m[k]; return ok }

// commaAfter returns the offset just past the comma that follows off.
func (f *File) commaAfter(off int) int {
	i := strings.IndexByte(f.Src[off:], ',')
	if i < 0 {
		return off
	}
	return off + i + 1
}

// escapeJSXText escapes text for a JSX text child.
func escapeJSXText(s string) string {
	r := strings.NewReplacer("&", "&amp;", "<", "&lt;", ">", "&gt;", "{", "&#123;", "}", "&#125;")
	return r.Replace(s)
}

func (e *editor) setText(f *File, el *ast.JSXElement, op Op) error {
	if op.Index == nil {
		return fmt.Errorf("give index, the child index of a text child (see jsx_inspect children)")
	}
	kids := f.children(el)
	idx := *op.Index
	if len(kids) == 0 && idx == 0 && !el.Opening.SelfClosing && el.Closing != nil {
		// An empty element gets its first text.
		e.apply(splice{el.Opening.End, el.Closing.Offset, escapeJSXText(op.Text)})
		return nil
	}
	if idx < 0 || idx >= len(kids) {
		return fmt.Errorf("<%s> has %d children; index %d is out of range", el.Opening.Name, len(kids), idx)
	}
	k := kids[idx]
	if k.Kind != "text" {
		return fmt.Errorf("child %d of <%s> is %s, not text", idx, el.Opening.Name, article(k.Kind))
	}
	e.apply(splice{k.Range.Start.Offset, k.Range.End.Offset, escapeJSXText(op.Text)})
	return nil
}

func article(kind string) string {
	if kind == "element" || kind == "expression" {
		return "an " + kind
	}
	return "a " + kind
}

// cut returns the span that removing el takes away: whole lines when el is
// alone on its lines, else the element and the spaces after it.
func (f *File) cut(start, end int) (int, int) {
	if f.startsLine(start) && f.endsLine(end) {
		from := f.lineStart(start)
		to := f.lineEnd(end)
		if strings.HasPrefix(f.Src[to:], "\r\n") {
			to += 2
		} else if to < len(f.Src) {
			to++
		}
		return from, to
	}
	to := end
	for to < len(f.Src) && (f.Src[to] == ' ' || f.Src[to] == '\t') {
		to++
	}
	if to == end || f.endsLine(to) {
		from := start
		for from > 0 && (f.Src[from-1] == ' ' || f.Src[from-1] == '\t') {
			from--
		}
		return from, end
	}
	return start, to
}

// reindent moves text written at indent from to indent to: every line after
// the first loses from and gains to.
func reindent(text, from, to, eol string) string {
	lines := strings.Split(strings.ReplaceAll(text, "\r\n", "\n"), "\n")
	for i := 1; i < len(lines); i++ {
		if lines[i] == "" {
			continue
		}
		lines[i] = to + strings.TrimPrefix(lines[i], from)
	}
	return strings.Join(lines, eol)
}

// placeNear returns the splice that puts text before or after the sibling
// that spans [tStart, tEnd), and the offset (in the text after the splice)
// where text starts. text is written at indent textIndent.
func (f *File) placeNear(tStart, tEnd int, after bool, text, textIndent string) (splice, int) {
	eol := f.eol()
	if f.startsLine(tStart) && f.endsLine(tEnd) {
		ind := f.indentOf(tStart)
		body := reindent(text, textIndent, ind, eol)
		if after {
			at := f.lineEnd(tEnd)
			return splice{at, at, eol + ind + body}, at + len(eol) + len(ind)
		}
		at := f.lineStart(tStart)
		return splice{at, at, ind + body + eol}, at + len(ind)
	}
	if after {
		return splice{tEnd, tEnd, " " + text}, tEnd + 1
	}
	return splice{tStart, tStart, text + " "}, tStart
}

// sibling reports whether el and the element at offset target are children
// of the same element or fragment.
func (f *File) sibling(el *ast.JSXElement, target int) (*ast.JSXElement, error) {
	t := f.elementAtOffset(target)
	if t == nil {
		return nil, fmt.Errorf("the target element is gone")
	}
	if t == el {
		return nil, fmt.Errorf("the target is the element itself")
	}
	_, owner, _, ok := f.parent(el)
	if !ok {
		return nil, fmt.Errorf("<%s> is not a child of an element (it is part of an expression); move the expression instead", el.Opening.Name)
	}
	_, towner, _, tok := f.parent(t)
	if !tok || towner != owner {
		return nil, fmt.Errorf("<%s> at %d:%d is not a sibling of <%s>: moves stay inside the same parent", t.Opening.Name, t.Position.Line, t.Position.Col, el.Opening.Name)
	}
	return t, nil
}

func (e *editor) move(f *File, el *ast.JSXElement, op Op, target int) (int, error) {
	if (op.Before == nil) == (op.After == nil) {
		return 0, fmt.Errorf("give before or after, the location of a sibling element")
	}
	if inMap, _, _ := f.context(el); inMap {
		return 0, fmt.Errorf("<%s> is rendered by a .map callback: every row comes from the same source, so it cannot move among its siblings", el.Opening.Name)
	}
	t, err := f.sibling(el, target)
	if err != nil {
		return 0, err
	}
	text := f.Src[el.Position.Offset:el.End]
	from, to := f.cut(el.Position.Offset, el.End)
	ins, at := f.placeNear(t.Position.Offset, t.End, op.After != nil, text, f.indentOf(el.Position.Offset))
	if from < ins.start {
		at -= to - from
	}
	e.apply(splice{from, to, ""}, ins)
	return at, nil
}

func (e *editor) remove(f *File, el *ast.JSXElement) error {
	if _, _, _, ok := f.parent(el); !ok {
		return fmt.Errorf("<%s> is not a child of an element (it is a component's return value or part of an expression); remove it with edit_file", el.Opening.Name)
	}
	from, to := f.cut(el.Position.Offset, el.End)
	e.apply(splice{from, to, ""})
	return nil
}

// checkSnippet reports whether jsx is a JSX snippet (one or more elements,
// text or expressions).
func checkSnippet(jsx string) error {
	if strings.TrimSpace(jsx) == "" {
		return fmt.Errorf("give jsx, the JSX to insert")
	}
	if _, errs := jsxsrc.Parse("x.tsx", "const __krate_x = <>"+jsx+"</>;\n"); len(errs) > 0 {
		return fmt.Errorf("jsx does not parse: %v", errs[0])
	}
	return nil
}

func (e *editor) insert(f *File, el *ast.JSXElement, op Op, target int) (int, error) {
	if err := checkSnippet(op.JSX); err != nil {
		return 0, err
	}
	jsx := strings.TrimSpace(strings.ReplaceAll(op.JSX, "\r\n", "\n"))
	eol := f.eol()
	start := el.Position.Offset
	var list []splice
	switch op.Position {
	case "before", "after":
		if _, _, _, ok := f.parent(el); !ok {
			return 0, fmt.Errorf("<%s> is not a child of an element; insert into its parent instead", el.Opening.Name)
		}
		s, at := f.placeNear(el.Position.Offset, el.End, op.Position == "after", jsx, "")
		list = append(list, s)
		if op.Position == "before" {
			start += len(s.text)
		}
		_ = at
	case "firstChild", "lastChild":
		if voidElements[strings.ToLower(el.Opening.Name)] {
			return 0, fmt.Errorf("<%s> is a void element and cannot have children", el.Opening.Name)
		}
		ind := f.indentOf(el.Position.Offset)
		child := ind + f.indentUnit()
		body := reindent(jsx, "", child, eol)
		switch {
		case el.Opening.SelfClosing:
			// <x /> becomes <x>...</x>.
			end := el.Opening.End - 2
			for end > el.Opening.NameEnd && (f.Src[end-1] == ' ' || f.Src[end-1] == '\t') {
				end--
			}
			inner := jsx
			if strings.Contains(jsx, "\n") {
				inner = eol + child + body + eol + ind
			}
			list = append(list, splice{end, el.Opening.End, ">" + inner + "</" + el.Opening.Name + ">"})
		case op.Position == "firstChild":
			at := el.Opening.End
			rest := f.Src[at:el.Closing.Offset]
			if trimmed := strings.TrimLeft(rest, " \t"); strings.HasPrefix(trimmed, "\n") || strings.HasPrefix(trimmed, "\r") {
				list = append(list, splice{at, at, eol + child + body})
			} else {
				list = append(list, splice{at, at, jsx})
			}
		default:
			at := el.Closing.Offset
			if f.startsLine(at) && f.Point(at).Line != f.Point(el.Opening.End).Line {
				ls := f.lineStart(at)
				list = append(list, splice{ls, ls, child + body + eol})
			} else {
				list = append(list, splice{at, at, jsx})
			}
		}
	default:
		return 0, fmt.Errorf("give position: firstChild, lastChild, before or after")
	}
	imp, err := f.importSplices(el, op.Imports)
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

// voidElements are the HTML elements without children.
var voidElements = map[string]bool{
	"area": true, "base": true, "br": true, "col": true, "embed": true, "hr": true, "img": true,
	"input": true, "link": true, "meta": true, "source": true, "track": true, "wbr": true,
}

// importSplices adds imports in first-request order. Collect the whole
// request before making splices so a module is only patched once.
func (f *File) importSplices(el *ast.JSXElement, specs []ImportSpec) ([]splice, error) {
	if len(specs) == 0 {
		return nil, nil
	}
	existing := f.imports()
	modules := map[string]*ast.ImportStmt{}
	for _, st := range f.Prog.Body {
		if im, ok := st.(*ast.ImportStmt); ok {
			from := importSource(im)
			if prev := modules[from]; prev == nil || prev.Namespace != "" {
				modules[from] = im
			}
		}
	}
	locals := f.nonImportBindings(el)
	type binding struct{ from, remote string }
	requested := map[string]binding{}
	add := func(from, local, remote string) (bool, error) {
		if !validName(local) || strings.ContainsAny(local, "-:") {
			return false, fmt.Errorf("%q is not an import name", local)
		}
		want := binding{from, remote}
		prev, found := requested[local]
		if !found {
			if im, name := f.importOf(local); im != nil {
				prev, found = binding{importSource(im), name}, true
			}
		}
		if locals[local] || (found && prev != want) {
			return false, fmt.Errorf("cannot import %s from %q: %s is already bound in %s; choose a different local name", local, from, local, f.Path)
		}
		requested[local] = want
		return !found, nil
	}
	pending := map[string]*ImportSpec{}
	var order []string
	for _, sp := range specs {
		if strings.TrimSpace(sp.From) == "" {
			return nil, fmt.Errorf("an import needs from")
		}
		dst := pending[sp.From]
		if dst == nil {
			dst = &ImportSpec{From: sp.From}
			pending[sp.From] = dst
			order = append(order, sp.From)
		}
		if sp.Default != "" {
			old := dst.Default
			if im := modules[sp.From]; im != nil && im.Default != "" {
				old = im.Default
			}
			if old != "" && old != sp.Default {
				return nil, fmt.Errorf("%s is already imported from %q as %s", sp.Default, sp.From, old)
			}
			if needed, err := add(sp.From, sp.Default, "default"); err != nil {
				return nil, err
			} else if needed {
				dst.Default = sp.Default
			}
		}
		for _, n := range sp.Names {
			if needed, err := add(sp.From, n, n); err != nil {
				return nil, err
			} else if needed {
				dst.Names = append(dst.Names, n)
			}
		}
	}
	var out []splice
	var fresh []string
	for _, from := range order {
		sp, im := pending[from], modules[from]
		if im != nil && sp.Default == "" && len(sp.Names) == 0 {
			continue
		}
		if im == nil || im.Namespace != "" {
			fresh = append(fresh, importLine(sp.Default, sp.Names, from))
			continue
		}
		s, err := f.mergeImport(im, sp.Default, sp.Names)
		if err != nil {
			return nil, err
		}
		out = append(out, s...)
	}
	if len(fresh) > 0 {
		at, prefix, suffix := f.newImportAt(existing)
		out = append(out, splice{at, at, prefix + strings.Join(fresh, f.eol()) + suffix})
	}
	return out, nil
}

// nonImportBindings includes names that could hide the requested import
// at the insertion site. Ignore the bodies of unrelated functions.
func (f *File) nonImportBindings(el *ast.JSXElement) map[string]bool {
	scope := f.stacks[el]
	names := map[string]bool{}
	var pattern func(ast.Expr)
	pattern = func(e ast.Expr) {
		switch p := e.(type) {
		case *ast.Identifier:
			names[p.Name] = true
		case *ast.ObjectExpr:
			for _, prop := range p.Properties {
				pattern(prop.Value)
			}
		case *ast.ArrayExpr:
			for _, item := range p.Elements {
				pattern(item)
			}
		case *ast.UnaryExpr:
			pattern(p.Arg)
		case *ast.BinaryExpr:
			pattern(p.Left)
		}
	}
	jsxsrc.Walk(f.Prog, func(n any, _ []any) bool {
		switch v := n.(type) {
		case *ast.FnDecl:
			names[v.Name] = true
			return within(scope, v)
		case *ast.ClassDecl:
			names[v.Name] = true
			return within(scope, v)
		case *ast.ArrowFn:
			if !within(scope, v) {
				return false
			}
			names[v.Name] = true
		case *ast.Param:
			names[v.Name] = true
			pattern(v.Target)
		case *ast.VarDecl:
			names[v.Name], names[v.RestName] = true, true
			for _, name := range v.Names {
				names[name] = true
			}
			pattern(v.Target)
		case *ast.CatchClause:
			if !within(scope, v) {
				return false
			}
			names[v.Param] = true
			pattern(v.ParamTarget)
		case *ast.ForInStmt:
			if v.Keyword != "" && within(scope, v) {
				pattern(v.Left)
			}
		case *ast.ClassMember, *ast.JSXElement:
			return within(scope, n)
		}
		return true
	})
	f.reserveTypeImports(names)
	return names
}

// reserveTypeImports includes type-only locals erased by the runtime AST.
// Adding a value import of the same name would break TypeScript checking.
func (f *File) reserveTypeImports(names map[string]bool) {
	toks := f.lexTokens()
	for i, tok := range toks {
		if tok.Kind != lexer.Import || i+2 >= len(toks) {
			continue
		}
		j := i + 1
		typeOnly := toks[j].Kind == lexer.Type_ && toks[j+1].Kind != lexer.From && toks[j+1].Kind != lexer.COMMA
		if typeOnly {
			j++
		}
		if j+1 < len(toks) && toks[j+1].Kind == lexer.COMMA {
			j += 2 // skip a value default before named imports
		}
		if j >= len(toks) {
			continue
		}
		if toks[j].Kind != lexer.LBRACE {
			if typeOnly {
				if toks[j].Kind == lexer.STAR && j+2 < len(toks) {
					j += 2 // * as Local
				}
				names[toks[j].Value] = true
			}
			continue
		}
		start := j + 1
		for j = start; j < len(toks); j++ {
			if toks[j].Kind != lexer.COMMA && toks[j].Kind != lexer.RBRACE {
				continue
			}
			// The last token is the local name even for "type X as Y".
			if j > start && (typeOnly || (toks[start].Kind == lexer.Type_ && j-start > 1)) {
				names[toks[j-1].Value] = true
			}
			if toks[j].Kind == lexer.RBRACE {
				break
			}
			start = j + 1
		}
	}
}

func importLine(def string, names []string, from string) string {
	return "import " + importClause(def, names) + jsQuote(from) + ";"
}

func importClause(def string, names []string) string {
	if def == "" && len(names) == 0 {
		return ""
	}
	var parts []string
	if def != "" {
		parts = append(parts, def)
	}
	if len(names) > 0 {
		parts = append(parts, "{ "+strings.Join(names, ", ")+" }")
	}
	return strings.Join(parts, ", ") + " from "
}

// newImportAt is where a new import declaration goes: after the last import,
// else at the top of the file (after a directive prologue).
func (f *File) newImportAt(existing []Import) (int, string, string) {
	eol := f.eol()
	end := 0
	if len(existing) > 0 {
		end = existing[len(existing)-1].Range.End.Offset
	} else {
		// Keep the whole directive prologue, including multiple directives
		// on one line. A declaration can follow the last one on that line.
		last := -1
		for _, st := range f.Prog.Body {
			es, ok := st.(*ast.ExprStmt)
			if !ok {
				break
			}
			if lit, ok := es.Expression.(*ast.Literal); !ok || lit.Kind != ast.StringLit {
				break
			}
			last = es.Position.Offset
		}
		if last >= 0 {
			tokens := f.lexTokens()
			if i := f.tokensFrom(last); i < len(tokens) && tokens[i].Offset == last {
				end = tokens[i].End
				if i+1 < len(tokens) && tokens[i+1].Kind == lexer.SEMI {
					end = tokens[i+1].End
				}
			}
		}
	}
	if end == 0 {
		return 0, "", eol
	}
	tail := strings.TrimSpace(f.Src[end:f.lineEnd(end)])
	if tail == "" || strings.HasPrefix(tail, "//") {
		return f.lineEnd(end), eol, ""
	}
	return end, eol, eol
}

// mergeImport adds a default and named imports to an existing declaration.
func (f *File) mergeImport(im *ast.ImportStmt, def string, names []string) ([]splice, error) {
	// Patch token boundaries, never text inside a comment attached to a name.
	toks := f.lexTokens()
	i := f.tokensFrom(im.Position.Offset)
	if i+1 >= len(toks) || toks[i].Kind != lexer.Import {
		return nil, fmt.Errorf("cannot read the import of %q", importSource(im))
	}
	j := i + 1
	if toks[j].Kind == lexer.String {
		// Upgrade a bare import in place, preserving its quote and attributes.
		at := toks[j].Offset
		return []splice{{at, at, importClause(def, names)}}, nil
	}
	if im.Default != "" {
		if j+1 >= len(toks) || toks[j+1].Kind != lexer.COMMA {
			// import Default from "x"
			at := toks[j].End
			return []splice{{at, at, ", { " + strings.Join(names, ", ") + " }"}}, nil
		}
		j += 2
	}
	if j >= len(toks) || toks[j].Kind != lexer.LBRACE {
		return nil, fmt.Errorf("cannot read the import of %q", importSource(im))
	}
	var out []splice
	if def != "" {
		at := toks[i].End
		out = append(out, splice{at, at, " " + def + ","})
	}
	if len(names) == 0 {
		return out, nil
	}
	for j++; j < len(toks) && toks[j].Kind != lexer.RBRACE; j++ {
	}
	if j >= len(toks) {
		return nil, fmt.Errorf("cannot read the import of %q", importSource(im))
	}
	last := toks[j-1]
	all := strings.Join(names, ", ")
	switch last.Kind {
	case lexer.LBRACE:
		all = " " + all + " "
	case lexer.COMMA:
		all = " " + all + ","
	default:
		all = ", " + all
	}
	return append(out, splice{last.End, last.End, all}), nil
}

// relImport is the import specifier of file to from the directory of from.
func relImport(from, to string) string {
	dir := path.Dir(from)
	to = strings.TrimSuffix(to, path.Ext(to))
	rel := relSlash(dir, to)
	if !strings.HasPrefix(rel, ".") {
		rel = "./" + rel
	}
	return rel
}

func relSlash(base, target string) string {
	b := strings.Split(path.Clean(base), "/")
	t := strings.Split(path.Clean(target), "/")
	if path.Clean(base) == "." {
		b = nil
	}
	i := 0
	for i < len(b) && i < len(t) && b[i] == t[i] {
		i++
	}
	var parts []string
	for j := i; j < len(b); j++ {
		parts = append(parts, "..")
	}
	parts = append(parts, t[i:]...)
	return strings.Join(parts, "/")
}
