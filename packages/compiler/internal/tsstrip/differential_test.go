package tsstrip

import (
	"fmt"
	"os"
	"path/filepath"
	"reflect"
	"regexp"
	"strconv"
	"strings"
	"testing"

	"github.com/kratejs/krate/packages/compiler/ast"
	"github.com/kratejs/krate/packages/compiler/internal/jsvalue"
	"github.com/kratejs/krate/packages/compiler/internal/lexer"
	"github.com/kratejs/krate/packages/compiler/internal/parser"
)

// The differential tests parse a TypeScript source directly and through
// esbuild and require the same tree. The normalisation covers only how esbuild
// reprints code that means the same:
//
//   - positions and source offsets (the direct parse has the exact ones);
//   - numeric literal spelling;
//   - `undefined` printed as `void 0`;
//   - an element without children written self-closing;
//   - `&&`, `||`, `??`, `===`, `!==`, `!`, `typeof` and `void` applied to a
//     literal, which esbuild evaluates;
//   - a template with substitutions that esbuild merged with a string added
//     to it;
//   - a string holding line breaks or double quotes, which esbuild may print
//     as a template;
//   - `{ a: a }` written as the shorthand `{ a }`;
//   - quotes and numbers inside patterns kept as text;
//   - a quoted property key that needs no quotes.
//
// Names must match exactly, including those esbuild renames because they
// shadow another binding.

type dumper struct {
	b strings.Builder
}

func canonicalNumber(s string) string {
	if f, ok := jsvalue.ParseNumberLiteral(s); ok {
		return jsvalue.NumberToString(f)
	}
	return strings.ReplaceAll(s, "_", "")
}

func canonicalText(src string) string {
	var out []string
	for _, t := range lexer.New(src).Tokenize() {
		v := t.Value
		switch t.Kind {
		case lexer.EOF, lexer.SEMI:
			continue
		case lexer.String:
			v = strconv.Quote(v[1 : len(v)-1])
		case lexer.Number:
			v = canonicalNumber(v)
		}
		// `{ a: a }` is `{ a }`.
		if n := len(out); n >= 3 && out[n-1] == ":" && out[n-2] == v && (out[n-3] == "{" || out[n-3] == ",") {
			out = out[:n-1]
			continue
		}
		out = append(out, v)
	}
	return strings.ReplaceAll(strings.Join(out, " "), "void 0", "undefined")
}

// stringValue is the value of a string literal or a template without
// substitutions.
func stringValue(e ast.Expr) (string, bool) {
	switch n := e.(type) {
	case *ast.Literal:
		return n.Value, n.Kind == ast.StringLit
	case *ast.TemplateExpr:
		if len(n.Parts) == 0 && len(n.Raw) == 1 {
			return cooked(n.Raw[0]), true
		}
	}
	return "", false
}

// cooked decodes a template chunk by way of the parser.
func cooked(raw string) string {
	raw = strings.ReplaceAll(raw, "\r\n", "\n")
	var b strings.Builder
	b.WriteByte('"')
	for i := 0; i < len(raw); i++ {
		switch c := raw[i]; {
		case c == '\\' && i+1 < len(raw):
			b.WriteString(raw[i : i+2])
			i++
		case c == '"':
			b.WriteString(`\"`)
		case c == '\n':
			b.WriteString(`\n`)
		default:
			b.WriteByte(c)
		}
	}
	b.WriteByte('"')
	p := parser.New(lexer.New(b.String() + ";").Tokenize())
	if prog := p.ParseProgram(); len(prog.Body) == 1 {
		if es, ok := prog.Body[0].(*ast.ExprStmt); ok {
			if l, ok := es.Expression.(*ast.Literal); ok {
				return l.Value
			}
		}
	}
	return raw
}

func stringNode(s string) *ast.Literal { return &ast.Literal{Kind: ast.StringLit, Value: s} }

// truth is the boolean value of a literal.
func truth(l *ast.Literal) (truthy, nullish bool) {
	switch l.Kind {
	case ast.StringLit:
		return l.Value != "", false
	case ast.NumberLit:
		return canonicalNumber(l.Value) != "0", false
	case ast.BoolLit:
		return l.Value == "true", false
	case ast.RegexpLit:
		return true, false
	}
	return false, true
}

// joinTemplate merges a string or template added to a template with
// substitutions into one template.
func joinTemplate(a, b ast.Expr) ast.Expr {
	x, ok := a.(*ast.TemplateExpr)
	y, ok2 := b.(*ast.TemplateExpr)
	escape := func(s string) string { return strings.ReplaceAll(s, `\`, `\\`) }
	if s, isString := stringValue(a); isString {
		x, ok = &ast.TemplateExpr{Raw: []string{escape(s)}}, true
	}
	if s, isString := stringValue(b); isString {
		y, ok2 = &ast.TemplateExpr{Raw: []string{escape(s)}}, true
	}
	if !ok || !ok2 || len(x.Parts)+len(y.Parts) == 0 {
		return nil
	}
	last := len(x.Raw) - 1
	raw := append(append([]string{}, x.Raw[:last]...), x.Raw[last]+y.Raw[0])
	return &ast.TemplateExpr{Parts: append(append([]ast.Expr{}, x.Parts...), y.Parts...), Raw: append(raw, y.Raw[1:]...)}
}

// fold applies the evaluation esbuild does while printing.
func fold(e ast.Expr) ast.Expr {
	switch n := e.(type) {
	case *ast.UnaryExpr:
		if l, ok := fold(n.Arg).(*ast.Literal); ok {
			switch n.Op {
			case "!":
				truthy, _ := truth(l)
				return &ast.Literal{Kind: ast.BoolLit, Value: strconv.FormatBool(!truthy)}
			case "typeof":
				kinds := map[ast.LitKind]string{ast.StringLit: "string", ast.NumberLit: "number", ast.BoolLit: "boolean"}
				if k, ok := kinds[l.Kind]; ok {
					return stringNode(k)
				}
			case "void":
				return &ast.Literal{Kind: ast.NullLit, Value: "undefined"}
			}
		}
	case *ast.TemplateExpr:
		if s, ok := stringValue(n); ok && strings.ContainsAny(s, "\n\"") {
			return stringNode(s)
		}
	case *ast.BinaryExpr:
		left, right := fold(n.Left), fold(n.Right)
		if l, ok := left.(*ast.Literal); ok {
			truthy, nullish := truth(l)
			switch {
			case n.Op == "&&" && truthy, n.Op == "||" && !truthy, n.Op == "??" && nullish:
				return right
			case n.Op == "&&", n.Op == "||", n.Op == "??":
				return left
			}
		}
		if b, ok := right.(*ast.Literal); ok && (n.Op == "===" || n.Op == "!==") {
			if a, ok := left.(*ast.Literal); ok && a.Kind == b.Kind && a.Kind != ast.RegexpLit {
				x, y := a.Value, b.Value
				if a.Kind == ast.NumberLit {
					x, y = canonicalNumber(x), canonicalNumber(y)
				}
				return &ast.Literal{Kind: ast.BoolLit, Value: strconv.FormatBool((x == y) == (n.Op == "==="))}
			}
		}
		if n.Op == "+" {
			if joined := joinTemplate(left, right); joined != nil {
				return joined
			}
			if inner, ok := left.(*ast.BinaryExpr); ok && inner.Op == "+" {
				if joined := joinTemplate(inner.Right, right); joined != nil {
					return &ast.BinaryExpr{Op: "+", Left: inner.Left, Right: joined}
				}
			}
		}
		return &ast.BinaryExpr{Op: n.Op, Left: left, Right: right}
	}
	return e
}

var identRe = regexp.MustCompile(`^[A-Za-z_$][\w$]*$`)

func (d *dumper) dump(v reflect.Value, depth int) {
	switch v.Kind() {
	case reflect.Interface:
		if v.IsNil() {
			d.b.WriteString("nil")
			return
		}
		if e, ok := v.Interface().(ast.Expr); ok {
			d.dump(reflect.ValueOf(fold(e)), depth)
			return
		}
		d.dump(v.Elem(), depth)
	case reflect.Pointer:
		if v.IsNil() {
			d.b.WriteString("nil")
			return
		}
		switch n := v.Interface().(type) {
		case *ast.Literal:
			value := n.Value
			if n.Kind == ast.NumberLit {
				value = canonicalNumber(value)
			}
			fmt.Fprintf(&d.b, "Literal(%d %q)", n.Kind, value)
			return
		case *ast.TemplateExpr:
			c := *n
			c.Raw = make([]string, len(n.Raw))
			for i, r := range n.Raw {
				c.Raw[i] = cooked(r)
			}
			v = reflect.ValueOf(&c)
		case *ast.UnaryExpr:
			if l, ok := n.Arg.(*ast.Literal); ok && n.Op == "void" && l.Value == "0" {
				fmt.Fprintf(&d.b, "Literal(%d %q)", ast.NullLit, "undefined")
				return
			}
		case *ast.TaggedTemplateExpr:
			// The raw text of a tagged template is observable.
			fmt.Fprintf(&d.b, "Tagged(%q ", n.Quasi.Raw)
			d.dump(reflect.ValueOf(&n.Tag).Elem(), depth)
			for i := range n.Quasi.Parts {
				d.dump(reflect.ValueOf(&n.Quasi.Parts[i]).Elem(), depth)
			}
			d.b.WriteString(")")
			return
		case *ast.Identifier:
			fmt.Fprintf(&d.b, "Id(%s)", n.Name)
			return
		case *ast.JSXElement:
			if len(n.Children) == 0 {
				c := *n
				o := *n.Opening
				o.SelfClosing, c.Closing, c.Opening = true, nil, &o
				v = reflect.ValueOf(&c)
			}
		case *ast.ObjectProp:
			c := *n
			if l, ok := fold(c.KeyExpr).(*ast.Literal); ok && c.Computed {
				c.Key = l.Value
			}
			if c.KeyQuoted && identRe.MatchString(c.Key) {
				c.KeyQuoted = false
			}
			value := c.Value
			if b, ok := value.(*ast.BinaryExpr); ok && b.Op == "=" {
				value = b.Left
			}
			if id, ok := value.(*ast.Identifier); ok && !c.Spread && !c.Computed && !c.KeyQuoted && id.Name == c.Key {
				c.Shorthand = true
			}
			v = reflect.ValueOf(&c)
		}
		d.dump(v.Elem(), depth)
	case reflect.Struct:
		t := v.Type()
		d.b.WriteString(t.Name())
		d.b.WriteString("{")
		for i := 0; i < v.NumField(); i++ {
			f := t.Field(i)
			if !f.IsExported() || f.Type == posType || v.Field(i).IsZero() {
				continue
			}
			switch f.Name {
			case "End", "NameEnd", "Offset", "Start", "Ref":
				continue
			}
			d.b.WriteString("\n" + strings.Repeat(" ", depth+1) + f.Name + ": ")
			if f.Type.Kind() == reflect.String {
				s := v.Field(i).String()
				switch {
				case f.Name == "Pattern" || f.Name == "Param" && t.Name() == "CatchClause":
					s = canonicalText(s)
				}
				fmt.Fprintf(&d.b, "%q", s)
				continue
			}
			d.dump(v.Field(i), depth+1)
		}
		d.b.WriteString("}")
	case reflect.Slice:
		d.b.WriteString("[")
		for i := 0; i < v.Len(); i++ {
			d.b.WriteString("\n" + strings.Repeat(" ", depth+1))
			d.dump(v.Index(i), depth+1)
		}
		d.b.WriteString("]")
	default:
		fmt.Fprintf(&d.b, "%v", v.Interface())
	}
}

func canonical(prog *ast.Program) string {
	d := &dumper{}
	d.dump(reflect.ValueOf(prog), 0)
	return d.b.String()
}

// firstDifference shows the lines around the first line where a and b differ.
func firstDifference(a, b string) string {
	x, y := strings.Split(a, "\n"), strings.Split(b, "\n")
	i := 0
	for i < len(x) && i < len(y) && x[i] == y[i] {
		i++
	}
	window := func(s []string) string { return strings.Join(s[max(i-6, 0):min(i+6, len(s))], "\n") }
	return "direct:\n" + window(x) + "\nesbuild:\n" + window(y)
}

// compareParses reports a difference between the two ways of parsing src. It
// returns the reason when src cannot be parsed directly.
func compareParses(t *testing.T, path, src string) string {
	t.Helper()
	direct, reason := parseDirect(path, src, Options{})
	stripped, errs := parseViaEsbuild(path, src, Options{})
	if reason != "" {
		return reason
	}
	if len(errs) > 0 {
		t.Errorf("%s: parsed directly, but esbuild rejects it: %v", path, errs)
		return ""
	}
	if a, b := canonical(direct), canonical(stripped); a != b {
		t.Errorf("%s: trees differ\n%s", path, firstDifference(a, b))
	}
	return ""
}

// corpusFiles lists the repository's own TypeScript sources.
func corpusFiles(t *testing.T) []string {
	t.Helper()
	repo := filepath.Join("..", "..", "..", "..")
	var out []string
	for _, root := range []string{"examples", "packages", "scripts"} {
		_ = filepath.WalkDir(filepath.Join(repo, root), func(path string, d os.DirEntry, err error) error {
			if err != nil {
				return nil
			}
			if d.IsDir() {
				// Dot directories and temporary projects hold generated files.
				switch name := d.Name(); {
				case name == "node_modules", name == "dist", name == "testdata", strings.HasPrefix(name, "."):
					return filepath.SkipDir
				}
				return nil
			}
			if Applies(path) && !strings.HasSuffix(path, ".d.ts") {
				out = append(out, path)
			}
			return nil
		})
	}
	return out
}

func TestDirectParseMatchesEsbuildOnCorpus(t *testing.T) {
	files := corpusFiles(t)
	if len(files) == 0 {
		t.Skip("no corpus files found")
	}
	direct, fallback := 0, []string{}
	for _, path := range files {
		data, err := os.ReadFile(path)
		if err != nil {
			t.Fatal(err)
		}
		src := BlankTierDecorators(path, string(data))
		if _, err := Strip(path, src, Options{}); err != nil {
			continue
		}
		if reason := compareParses(t, path, src); reason != "" {
			fallback = append(fallback, path+": "+reason)
		} else {
			direct++
		}
	}
	t.Logf("%d files parsed directly, %d fall back:\n%s", direct, len(fallback), strings.Join(fallback, "\n"))
	// Almost everything must take the direct parse, or it is not worth having.
	if len(fallback)*50 > len(files) {
		t.Errorf("%d of %d files fall back to esbuild", len(fallback), len(files))
	}
}

// TestDirectParsePositions checks that every identifier of a direct parse
// points at its own spelling in the source, with a matching line and column.
func TestDirectParsePositions(t *testing.T) {
	checked, mapped, differing := 0, 0, 0
	for _, path := range corpusFiles(t) {
		data, err := os.ReadFile(path)
		if err != nil {
			t.Fatal(err)
		}
		src := BlankTierDecorators(path, string(data))
		prog, reason := parseDirect(path, src, Options{})
		if reason != "" {
			continue
		}
		index := newTextIndex(src)
		// The identifier a `for (const x of y)` makes sits at the keyword.
		synthetic := map[ast.Node]bool{}
		walkNodes(reflect.ValueOf(prog), func(n ast.Node) {
			if loop, ok := n.(*ast.ForInStmt); ok && loop.Keyword != "" {
				if id, ok := loop.Left.(*ast.Identifier); ok {
					synthetic[id] = true
				}
			}
			id, ok := n.(*ast.Identifier)
			if !ok || synthetic[id] {
				return
			}
			// `export = x` becomes `module.exports = x`.
			if (id.Name == "module" || id.Name == "exports") && strings.HasPrefix(src[id.Position.Offset:], "export") {
				return
			}
			checked++
			at := id.Position
			// A renamed binding is spelled without its suffix.
			name := id.Name
			for at.Offset <= len(src) && !strings.HasPrefix(src[at.Offset:], name) &&
				name != "" && name[len(name)-1] >= '0' && name[len(name)-1] <= '9' {
				name = name[:len(name)-1]
			}
			line, col := index.kratePos(at.Offset)
			if !strings.HasPrefix(src[at.Offset:], name) || line != at.Line || col != at.Col {
				t.Errorf("%s: identifier %s at %+v", path, id.Name, at)
			}
		})
		stripped, errs := parseViaEsbuild(path, src, Options{})
		if len(errs) == 0 {
			a, b := collectPositions(prog), collectPositions(stripped)
			if len(a) == len(b) {
				for i := range a {
					mapped++
					if a[i] != b[i] {
						differing++
					}
				}
			}
		}
		if t.Failed() {
			break
		}
	}
	t.Logf("checked %d identifiers; %d of %d comparable node positions differ from the esbuild source map", checked, differing, mapped)
}

func walkNodes(v reflect.Value, visit func(ast.Node)) {
	switch v.Kind() {
	case reflect.Pointer:
		if v.IsNil() {
			return
		}
		if n, ok := v.Interface().(ast.Node); ok {
			visit(n)
		}
		walkNodes(v.Elem(), visit)
	case reflect.Interface:
		if !v.IsNil() {
			walkNodes(v.Elem(), visit)
		}
	case reflect.Struct:
		for i := 0; i < v.NumField(); i++ {
			if v.Type().Field(i).IsExported() {
				walkNodes(v.Field(i), visit)
			}
		}
	case reflect.Slice:
		for i := 0; i < v.Len(); i++ {
			walkNodes(v.Index(i), visit)
		}
	}
}
