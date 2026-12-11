package parser

import (
	"math"
	"reflect"
	"regexp"
	"strconv"
	"strings"

	"github.com/kratejs/krate/packages/compiler/ast"
	"github.com/kratejs/krate/packages/compiler/internal/jsnum"
	"github.com/kratejs/krate/packages/compiler/internal/lexer"
)

// Lowering of the TypeScript constructs with runtime meaning, to the
// JavaScript esbuild produces for them.
//
// esbuild resolves every name to a binding. This pass does not: it handles the
// cases where a name can only mean one thing and reports an error for the
// rest, so that the file falls back to esbuild.

// bail reports a construct this pass does not reproduce.
func (p *Parser) bail(pos ast.Pos, what string) {
	p.errAtPos(pos, what+" is not supported by the direct TypeScript parser", "")
}

// lowerParamProps turns constructor parameter properties into fields assigned
// in the constructor.
func (p *Parser) lowerParamProps(decl *ast.ClassDecl, ctor *ast.ClassMember, props []paramProp) {
	assigns := make([]ast.Stmt, 0, len(props))
	fields := make([]*ast.ClassMember, 0, len(props))
	for _, prop := range props {
		target := &ast.MemberExpr{
			Position: prop.pos,
			Object:   &ast.ThisExpr{Position: prop.pos},
			Property: &ast.Identifier{Position: prop.pos, Name: prop.name},
		}
		assigns = append(assigns, assignStmt(prop.pos, target, &ast.Identifier{Position: prop.pos, Name: prop.name}))
		fields = append(fields, &ast.ClassMember{Position: prop.pos, Kind: ast.ClassField, Name: prop.name})
	}
	at := 0
	if decl.SuperClass != nil {
		calls := 0
		walkAST(ctor, func(n any) bool {
			if call, ok := n.(*ast.CallExpr); ok {
				if id, ok := call.Callee.(*ast.Identifier); ok && id.Name == "super" {
					calls++
				}
			}
			_, nested := n.(*ast.ClassDecl)
			return !nested
		})
		at = -1
		for i, s := range ctor.Body {
			if es, ok := s.(*ast.ExprStmt); ok {
				if call, ok := es.Expression.(*ast.CallExpr); ok {
					if id, ok := call.Callee.(*ast.Identifier); ok && id.Name == "super" {
						at = i + 1
						break
					}
				}
			}
		}
		if calls != 1 || at < 0 {
			p.bail(ctor.Position, "a parameter property in a constructor that does not call super() once, as a statement of its own,")
			return
		}
	}
	body := append([]ast.Stmt{}, ctor.Body[:at]...)
	body = append(body, assigns...)
	ctor.Body = append(body, ctor.Body[at:]...)
	// esbuild writes the constructor first, then the new fields, so they are
	// defined before the fields the class declares.
	members := append([]*ast.ClassMember{ctor}, fields...)
	for _, m := range decl.Members {
		if m != ctor {
			members = append(members, m)
		}
	}
	decl.Members = members
}

func assignStmt(pos ast.Pos, target, value ast.Expr) ast.Stmt {
	return &ast.ExprStmt{Position: pos, Expression: &ast.BinaryExpr{Position: pos, Left: target, Op: "=", Right: value}}
}

// patternNames reports the names bound by a binding pattern.
func patternNames(e ast.Expr, add func(string)) {
	switch n := e.(type) {
	case *ast.Identifier:
		add(n.Name)
	case *ast.ObjectExpr:
		for _, prop := range n.Properties {
			patternNames(prop.Value, add)
		}
	case *ast.ArrayExpr:
		for _, el := range n.Elements {
			patternNames(el, add)
		}
	case *ast.BinaryExpr:
		patternNames(n.Left, add)
	case *ast.UnaryExpr:
		patternNames(n.Arg, add)
	}
}

// countBindings counts the declarations of every name in the program.
func countBindings(prog *ast.Program) map[string]int {
	count := map[string]int{}
	add := func(name string) {
		if name != "" {
			count[name]++
		}
	}
	walkAST(prog, func(node any) bool {
		switch n := node.(type) {
		case *ast.VarDecl:
			if n.IsDestructuring {
				patternNames(n.Target, add)
			} else {
				add(n.Name)
			}
		case *ast.FnDecl:
			add(n.Name)
		case *ast.ClassDecl:
			add(n.Name)
		case *ast.ArrowFn:
			add(n.Name)
		case *ast.Param:
			if n.Target != nil {
				patternNames(n.Target, add)
			} else {
				add(n.Name)
			}
		case *ast.CatchClause:
			if n.ParamTarget != nil {
				patternNames(n.ParamTarget, add)
			} else {
				add(n.Param)
			}
		case *ast.ForInStmt:
			if n.Keyword != "" {
				patternNames(n.Left, add)
			}
		case *ast.ImportStmt:
			add(n.Default)
			add(n.Namespace)
			for _, s := range n.Named {
				add(s.Local)
			}
		case *tsEnumStmt:
			add(n.Name)
		case *tsNamespaceStmt:
			add(n.Name)
		case *tsImportEqualsStmt:
			add(n.Name)
		}
		return true
	})
	return count
}

var wordRe = regexp.MustCompile(`[\p{L}\p{N}_$]+`)

// textMentions reports whether source text kept in the tree, or a tag name,
// refers to one of names. Rewriting the tree would not reach it.
func textMentions(root any, names map[string]bool) (ast.Pos, bool) {
	var at ast.Pos
	found := false
	check := func(text string, pos ast.Pos) {
		for _, w := range wordRe.FindAllString(text, -1) {
			if names[w] && !found {
				at, found = pos, true
			}
		}
	}
	walkAST(root, func(node any) bool {
		switch n := node.(type) {
		case *ast.VarDecl:
			if n.IsDestructuring && n.Target != nil {
				check(n.Pattern, n.Target.Pos())
			}
		case *ast.Param:
			check(n.Pattern, n.Position)
		case *ast.CatchClause:
			if n.ParamTarget != nil {
				check(n.Param, n.Position)
			}
		case *ast.JSXElement:
			root, _, _ := strings.Cut(n.Opening.Name, ".")
			check(root, n.Position)
		}
		return !found
	})
	return at, found
}

type listKind int

const (
	listModule listKind = iota
	listNamespace
	listBlock
)

type lowerer struct {
	p     *Parser
	binds map[string]int
}

// tsEnumGroup is the declarations of one enum within one statement list.
type tsEnumGroup struct {
	name    string
	members map[string]bool
	values  map[string]enumValue
}

type enumValue struct {
	isString bool
	num      float64
	str      string
}

// lowerTypeScript replaces the TypeScript placeholders in prog and drops
// exports that only name a type.
func (p *Parser) lowerTypeScript(prog *ast.Program) {
	if p.lower {
		l := &lowerer{p: p, binds: countBindings(prog)}
		l.list(&prog.Body, listModule, "", nil)
		if len(p.errs) > 0 {
			return
		}
		l.exportAssign(prog)
	}
	p.dropTypeExports(prog)
	p.checkDuplicateExports(prog)
	if len(p.errs) == 0 {
		p.renameShadowed(prog)
	}
}

// checkDuplicateExports reports a name exported twice.
func (p *Parser) checkDuplicateExports(prog *ast.Program) {
	seen := map[string]bool{}
	var at ast.Pos
	add := func(name string) {
		if name == "" {
			return
		}
		if seen[name] {
			p.errAtPos(at, "multiple exports with the same name `"+name+"`", "export each name once")
		}
		seen[name] = true
	}
	for _, s := range prog.Body {
		exp, ok := s.(*ast.ExportStmt)
		if !ok {
			continue
		}
		at = exp.Position
		switch {
		case exp.Default:
			add("default")
		case exp.Declaration != nil:
			switch d := exp.Declaration.(type) {
			case *ast.FnDecl:
				add(d.Name)
			case *ast.ClassDecl:
				add(d.Name)
			case *ast.VarStmt:
				for _, v := range d.Decls {
					if v.IsDestructuring {
						patternNames(v.Target, add)
					} else {
						add(v.Name)
					}
				}
			}
		}
		add(exp.Namespace)
		for _, n := range exp.Named {
			add(n.Remote)
		}
		for _, n := range exp.ReexportNamed {
			add(n.Remote)
		}
	}
}

// unwrapDecl returns the declaration a statement makes and whether it is
// exported.
func unwrapDecl(s ast.Stmt) (ast.Stmt, bool) {
	if exp, ok := s.(*ast.ExportStmt); ok && exp.Declaration != nil && !exp.Default {
		return exp.Declaration, true
	}
	return s, false
}

// list lowers one statement list. ns names the namespace whose body it is,
// and outer holds the enums visible from enclosing lists.
func (l *lowerer) list(list *[]ast.Stmt, kind listKind, ns string, outer []*tsEnumGroup) {
	p := l.p
	enums, order := l.checkGroups(*list)
	if len(p.errs) > 0 {
		return
	}
	// Enums come first, as in esbuild, so every use in the list can see their
	// values; each one sees only the values of those before it.
	visible := append([]*tsEnumGroup{}, outer...)
	for _, s := range *list {
		if d, _ := unwrapDecl(s); d != nil {
			if e, ok := d.(*tsEnumStmt); ok {
				g := enums[e.Name]
				l.evalEnum(e, g, append(visible, order...))
			}
		}
	}
	if len(p.errs) > 0 {
		return
	}
	if len(order) > 0 {
		r := &exprRewriter{hook: inlineHook(order, l.binds)}
		names := map[string]bool{}
		for _, g := range order {
			names[g.name] = true
		}
		for i, s := range *list {
			if d, _ := unwrapDecl(s); d != nil {
				if _, own := d.(*tsEnumStmt); own {
					continue
				}
			}
			r.node((*list)[i])
		}
		l.checkInlinedText(*list, names)
	}
	l.rewriteNamespaces(*list)
	if len(p.errs) > 0 {
		return
	}
	visible = append(visible, order...)
	for _, s := range *list {
		d, _ := unwrapDecl(s)
		if n, ok := d.(*tsNamespaceStmt); ok {
			l.list(&n.Body, listNamespace, n.Name, visible)
			continue
		}
		l.nested(s, visible)
	}
	if len(p.errs) > 0 {
		return
	}
	l.emit(list, kind, ns)
}

// nested lowers the statement lists inside s.
func (l *lowerer) nested(s ast.Stmt, visible []*tsEnumGroup) {
	var walk func(v reflect.Value)
	walk = func(v reflect.Value) {
		switch v.Kind() {
		case reflect.Pointer:
			if v.IsNil() {
				return
			}
			if c, ok := v.Interface().(*ast.CaseClause); ok {
				for _, st := range c.Body {
					if isTSPlaceholder(st) {
						l.p.bail(st.Pos(), "this declaration in a switch case")
					}
				}
			}
			walk(v.Elem())
		case reflect.Interface:
			if !v.IsNil() {
				walk(v.Elem())
			}
		case reflect.Struct:
			for i := 0; i < v.NumField(); i++ {
				if v.Type().Field(i).IsExported() {
					walk(v.Field(i))
				}
			}
		case reflect.Slice:
			if v.Type() == stmtListType && v.CanAddr() {
				l.list(v.Addr().Interface().(*[]ast.Stmt), listBlock, "", visible)
				return
			}
			for i := 0; i < v.Len(); i++ {
				walk(v.Index(i))
			}
		}
	}
	walk(reflect.ValueOf(s))
}

var stmtListType = reflect.TypeOf([]ast.Stmt(nil))

func isTSPlaceholder(s ast.Stmt) bool {
	d, _ := unwrapDecl(s)
	switch d.(type) {
	case *tsEnumStmt, *tsNamespaceStmt, *tsImportEqualsStmt:
		return true
	}
	return false
}

// checkGroups checks that every enum and namespace name declared in list is
// declared nowhere else, apart from the declarations it merges with.
func (l *lowerer) checkGroups(list []ast.Stmt) (map[string]*tsEnumGroup, []*tsEnumGroup) {
	type group struct {
		n                 int
		enum, ns, value   bool
		exported, unequal bool
		at                ast.Pos
	}
	groups := map[string]*group{}
	var names []string
	enums := map[string]*tsEnumGroup{}
	var order []*tsEnumGroup
	for _, s := range list {
		d, exported := unwrapDecl(s)
		if exp, ok := s.(*ast.ExportStmt); ok && exp.Default {
			d = exp.Declaration
		}
		name := ""
		var isEnum, isNS bool
		switch n := d.(type) {
		case *tsEnumStmt:
			name, isEnum = n.Name, true
		case *tsNamespaceStmt:
			name, isNS = n.Name, true
		case *ast.FnDecl:
			name = n.Name
		case *ast.ClassDecl:
			name = n.Name
		}
		if name == "" {
			continue
		}
		g := groups[name]
		if g == nil {
			g = &group{exported: exported}
			groups[name] = g
			names = append(names, name)
		}
		g.n++
		switch {
		case isEnum:
			if g.ns || g.value {
				l.p.bail(d.Pos(), "this merge of `"+name+"` declarations")
			}
			g.enum, g.at = true, d.Pos()
			e := enums[name]
			if e == nil {
				e = &tsEnumGroup{name: name, members: map[string]bool{}, values: map[string]enumValue{}}
				enums[name] = e
				order = append(order, e)
			}
			for _, m := range d.(*tsEnumStmt).Members {
				e.members[m.Name] = true
			}
			g.unequal = g.unequal || exported != g.exported
		case isNS:
			g.ns, g.at = true, d.Pos()
			g.unequal = g.unequal || exported != g.exported
		default:
			if g.ns || g.enum {
				l.p.bail(d.Pos(), "a function or class declared after the namespace or enum it merges with")
			}
			g.value = true
		}
	}
	for _, name := range names {
		g := groups[name]
		if !g.enum && !g.ns {
			continue
		}
		if g.unequal {
			l.p.bail(g.at, "merging exported and local declarations of `"+name+"`")
		}
		if l.binds[name] != g.n {
			l.p.bail(g.at, "reusing the enum or namespace name `"+name+"` for another binding")
		}
	}
	return enums, order
}

// inlineHook replaces reads of constant enum members with their values.
func inlineHook(groups []*tsEnumGroup, binds map[string]int) func(ast.Expr, exprUse) ast.Expr {
	return func(e ast.Expr, use exprUse) ast.Expr {
		m, ok := e.(*ast.MemberExpr)
		if !ok || m.Optional || use == useTarget {
			return nil
		}
		obj, ok := m.Object.(*ast.Identifier)
		if !ok {
			return nil
		}
		name := ""
		switch prop := m.Property.(type) {
		case *ast.Identifier:
			if !m.Computed {
				name = prop.Name
			}
		case *ast.Literal:
			if m.Computed && prop.Kind == ast.StringLit {
				name = prop.Value
			}
		}
		for i := len(groups) - 1; i >= 0; i-- {
			if g := groups[i]; g.name == obj.Name {
				if v, ok := g.values[name]; ok {
					return enumConstant(v, m.Position, binds)
				}
				return nil
			}
		}
		return nil
	}
}

// checkInlinedText reports a pattern kept as text, or a tag, that reads an
// enum which was inlined in the tree.
func (l *lowerer) checkInlinedText(list []ast.Stmt, names map[string]bool) {
	var quoted []string
	for n := range names {
		quoted = append(quoted, regexp.QuoteMeta(n))
	}
	use := regexp.MustCompile(`(^|[^\p{L}\p{N}_$.])(` + strings.Join(quoted, "|") + `)\s*[.\[]`)
	for _, s := range list {
		walkAST(s, func(node any) bool {
			text, pos := "", ast.Pos{}
			switch n := node.(type) {
			case *ast.VarDecl:
				if n.IsDestructuring && n.Target != nil {
					text, pos = n.Pattern, n.Target.Pos()
				}
			case *ast.Param:
				text, pos = n.Pattern, n.Position
			case *ast.JSXElement:
				text, pos = n.Opening.Name, n.Position
			}
			if text != "" && use.MatchString(text) {
				l.p.bail(pos, "an enum member in a destructuring default or a tag name")
			}
			return true
		})
	}
}

func (l *lowerer) evalEnum(e *tsEnumStmt, g *tsEnumGroup, visible []*tsEnumGroup) {
	p := l.p
	next, numeric := 0.0, true
	for _, m := range e.Members {
		if m.Value == nil {
			if numeric {
				v := enumValue{num: next}
				g.values[m.Name] = v
				m.Value = enumConstant(v, m.Position, l.binds)
				next++
			} else {
				m.Value = &ast.UnaryExpr{Position: m.Position, Op: "void", Arg: &ast.Literal{Position: m.Position, Kind: ast.NumberLit, Value: "0"}}
			}
			continue
		}
		numeric = false
		if bad, ok := unsupportedInEnum(m.Value); ok {
			p.bail(bad, "this expression in an enum member")
			return
		}
		inline := inlineHook(visible, l.binds)
		r := &exprRewriter{hook: func(x ast.Expr, use exprUse) ast.Expr {
			if id, ok := x.(*ast.Identifier); ok && use != useTarget && g.members[id.Name] {
				if v, ok := g.values[id.Name]; ok {
					return enumConstant(v, id.Position, l.binds)
				}
				ref := ast.Expr(&ast.MemberExpr{
					Position: id.Position,
					Object:   &ast.Identifier{Position: id.Position, Name: g.name},
					Property: &ast.Identifier{Position: id.Position, Name: id.Name},
				})
				if use == useCallee {
					ref = detached(ref)
				}
				return ref
			}
			return inline(x, use)
		}}
		r.expr(&m.Value, useValue)
		v, kind := l.fold(m.Value)
		switch kind {
		case foldNumber, foldString:
			g.values[m.Name] = v
			m.Value = enumConstant(v, m.Value.Pos(), l.binds)
			if !v.isString {
				next, numeric = v.num+1, true
			}
		case foldUnsupported:
			p.bail(m.Value.Pos(), "this constant expression in an enum member")
			return
		}
	}
}

func unsupportedInEnum(e ast.Expr) (ast.Pos, bool) {
	var at ast.Pos
	found := false
	root := &struct{ E ast.Expr }{e}
	walkAST(root, func(node any) bool {
		var pos ast.Pos
		bad := false
		switch n := node.(type) {
		case *ast.ThisExpr:
			pos, bad = n.Position, true
		case *ast.ArrowFn:
			pos, bad = n.Position, true
		case *ast.ClassExpr:
			pos, bad = n.Position, true
		case *ast.AwaitExpr:
			pos, bad = n.Position, true
		case *ast.JSXElement:
			pos, bad = n.Position, true
		case *ast.JSXFragment:
			pos, bad = n.Position, true
		case *ast.BinaryExpr:
			pos, bad = n.Position, assignOps[n.Op]
		case *ast.UnaryExpr:
			pos, bad = n.Position, n.Op == "++" || n.Op == "--" || strings.HasPrefix(n.Op, "yield")
		case *ast.Identifier:
			pos, bad = n.Position, n.Name == "super"
		}
		if bad && !found {
			at, found = pos, true
		}
		return !found
	})
	return at, found
}

type foldKind int

const (
	// foldNone is a value only known at run time.
	foldNone foldKind = iota
	foldNumber
	foldString
	// foldUnsupported is an expression esbuild may evaluate in a way this
	// pass does not.
	foldUnsupported
)

func (l *lowerer) fold(e ast.Expr) (enumValue, foldKind) {
	switch n := e.(type) {
	case *ast.Literal:
		switch n.Kind {
		case ast.StringLit:
			return enumValue{isString: true, str: n.Value}, foldString
		case ast.NumberLit:
			if f, ok := numberValue(n.Value); ok {
				return enumValue{num: f}, foldNumber
			}
			return enumValue{}, foldUnsupported
		}
	case *ast.TemplateExpr:
		if len(n.Parts) == 0 && len(n.Raw) == 1 {
			raw := strings.ReplaceAll(strings.ReplaceAll(n.Raw[0], "\r\n", "\n"), "\r", "\n")
			return enumValue{isString: true, str: unescapeJS(raw)}, foldString
		}
		for _, part := range n.Parts {
			if _, k := l.fold(part); k != foldNone {
				return enumValue{}, foldUnsupported
			}
		}
	case *ast.Identifier:
		if l.binds[n.Name] == 0 {
			switch n.Name {
			case "NaN":
				return enumValue{num: math.NaN()}, foldNumber
			case "Infinity":
				return enumValue{num: math.Inf(1)}, foldNumber
			}
		}
	case *ast.ParenExpr:
		return l.fold(n.Expr)
	case *ast.UnaryExpr:
		if n.Op != "-" && n.Op != "+" && n.Op != "~" {
			return enumValue{}, foldNone
		}
		v, k := l.fold(n.Arg)
		if k == foldNumber {
			switch n.Op {
			case "-":
				v.num = -v.num
			case "~":
				v.num = float64(^toInt32(v.num))
			}
			return v, foldNumber
		}
		if _, lit := n.Arg.(*ast.Literal); lit || k == foldString || k == foldUnsupported {
			return enumValue{}, foldUnsupported
		}
	case *ast.ConditionalExpr:
		return enumValue{}, foldUnsupported
	case *ast.BinaryExpr:
		switch n.Op {
		case "||", "&&", "??", ",":
			return enumValue{}, foldUnsupported
		case "+", "-", "*", "/", "%", "**", "<<", ">>", ">>>", "&", "|", "^":
		default:
			return enumValue{}, foldNone
		}
		a, ak := l.fold(n.Left)
		b, bk := l.fold(n.Right)
		if ak == foldUnsupported || bk == foldUnsupported {
			return enumValue{}, foldUnsupported
		}
		if ak == foldNumber && bk == foldNumber {
			return enumValue{num: arithmetic(n.Op, a.num, b.num)}, foldNumber
		}
		if n.Op == "+" {
			if ak == foldString && bk == foldString {
				return enumValue{isString: true, str: a.str + b.str}, foldString
			}
			_, al := n.Left.(*ast.Literal)
			_, bl := n.Right.(*ast.Literal)
			if ak == foldString && (bk == foldNumber || bl) || bk == foldString && (ak == foldNumber || al) {
				return enumValue{}, foldUnsupported
			}
		}
	}
	return enumValue{}, foldNone
}

func arithmetic(op string, a, b float64) float64 {
	switch op {
	case "+":
		return a + b
	case "-":
		return a - b
	case "*":
		return a * b
	case "/":
		return a / b
	case "%":
		return math.Mod(a, b)
	case "**":
		return math.Pow(a, b)
	case "<<":
		return float64(toInt32(a) << (uint32(toInt32(b)) & 31))
	case ">>":
		return float64(toInt32(a) >> (uint32(toInt32(b)) & 31))
	case ">>>":
		return float64(uint32(toInt32(a)) >> (uint32(toInt32(b)) & 31))
	case "&":
		return float64(toInt32(a) & toInt32(b))
	case "|":
		return float64(toInt32(a) | toInt32(b))
	}
	return float64(toInt32(a) ^ toInt32(b))
}

// toInt32 is the ECMAScript ToInt32 conversion.
func toInt32(f float64) int32 {
	if math.IsNaN(f) || math.IsInf(f, 0) {
		return 0
	}
	return int32(uint32(int64(math.Mod(math.Trunc(f), 1<<32))))
}

// numberValue is the value of a number literal; ok is false for a BigInt.
func numberValue(v string) (float64, bool) {
	v = plainNumber(v)
	if strings.HasSuffix(v, "n") {
		return 0, false
	}
	if len(v) > 1 && v[0] == '0' && v[1] >= '0' && v[1] <= '9' {
		n, err := strconv.ParseUint(v, 8, 64)
		return float64(n), err == nil
	}
	f, err := strconv.ParseFloat(v, 64)
	if ne, ok := err.(*strconv.NumError); ok && ne.Err == strconv.ErrRange {
		return f, true
	}
	return f, err == nil
}

// enumConstant is the expression for a constant member value, shaped as the
// parser reads esbuild's printing of it.
func enumConstant(v enumValue, pos ast.Pos, binds map[string]int) ast.Expr {
	if v.isString {
		return &ast.Literal{Position: pos, Kind: ast.StringLit, Value: v.str}
	}
	neg := math.Signbit(v.num) && !math.IsNaN(v.num)
	abs := math.Abs(v.num)
	var out ast.Expr
	switch {
	case math.IsNaN(v.num) && binds["NaN"] == 0:
		out = &ast.Identifier{Position: pos, Name: "NaN"}
	case math.IsNaN(v.num):
		out = &ast.BinaryExpr{Position: pos, Op: "/",
			Left:  &ast.Literal{Position: pos, Kind: ast.NumberLit, Value: "0"},
			Right: &ast.Literal{Position: pos, Kind: ast.NumberLit, Value: "0"}}
	case math.IsInf(abs, 1) && binds["Infinity"] == 0:
		out = &ast.Identifier{Position: pos, Name: "Infinity"}
	case math.IsInf(abs, 1):
		out = &ast.BinaryExpr{Position: pos, Op: "/",
			Left:  &ast.Literal{Position: pos, Kind: ast.NumberLit, Value: "1"},
			Right: &ast.Literal{Position: pos, Kind: ast.NumberLit, Value: "0"}}
	default:
		out = &ast.Literal{Position: pos, Kind: ast.NumberLit, Value: jsnum.ToString(abs)}
	}
	if neg {
		out = &ast.UnaryExpr{Position: pos, Op: "-", Arg: out}
	}
	return out
}

// knownString reports an expression whose value is certainly a string, which
// gets no reverse mapping.
func knownString(e ast.Expr) bool {
	switch n := e.(type) {
	case *ast.Literal:
		return n.Kind == ast.StringLit
	case *ast.TemplateExpr:
		return true
	case *ast.ParenExpr:
		return knownString(n.Expr)
	case *ast.UnaryExpr:
		return n.Op == "typeof"
	case *ast.BinaryExpr:
		return n.Op == "+" && (knownString(n.Left) || knownString(n.Right))
	}
	return false
}

// detached keeps a rewritten callee from gaining a `this`: `f()` becomes
// `(0, ns.f)()`.
func detached(e ast.Expr) ast.Expr {
	return &ast.BinaryExpr{Position: e.Pos(), Op: ",",
		Left: &ast.Literal{Position: e.Pos(), Kind: ast.NumberLit, Value: "0"}, Right: e}
}

// rewriteNamespaces turns references to exported members inside the
// namespaces of list into property accesses on the namespace object.
func (l *lowerer) rewriteNamespaces(list []ast.Stmt) {
	p := l.p
	blocks := map[string][]*tsNamespaceStmt{}
	var names []string
	for _, s := range list {
		d, _ := unwrapDecl(s)
		if n, ok := d.(*tsNamespaceStmt); ok {
			if blocks[n.Name] == nil {
				names = append(names, n.Name)
			}
			blocks[n.Name] = append(blocks[n.Name], n)
		}
	}
	for _, name := range names {
		group := blocks[name]
		type export struct {
			block     int
			variable  bool
			enum      bool
			count     int
			firstDecl ast.Pos
		}
		exports := map[string]*export{}
		var exportNames []string
		add := func(block int, n string, variable, enum bool, pos ast.Pos) {
			e := exports[n]
			if e == nil {
				e = &export{block: block, variable: variable, enum: enum, firstDecl: pos}
				exports[n] = e
				exportNames = append(exportNames, n)
			} else if e.block != block && !(e.variable && variable) {
				p.bail(pos, "exporting `"+n+"` from two blocks of a namespace")
			}
			e.count++
		}
		for i, block := range group {
			walkNamespaceBody(block.Body, p)
			for _, s := range block.Body {
				d, exported := unwrapDecl(s)
				if !exported {
					continue
				}
				switch n := d.(type) {
				case *ast.VarStmt:
					for _, decl := range n.Decls {
						if decl.IsDestructuring || n.Kind != ast.VarVar && n.Kind != ast.VarLet && n.Kind != ast.VarConst {
							p.bail(n.Position, "exporting a destructuring or `using` declaration from a namespace")
							return
						}
						add(i, decl.Name, true, false, n.Position)
					}
				case *ast.FnDecl:
					add(i, n.Name, false, false, n.Position)
				case *ast.ClassDecl:
					add(i, n.Name, false, false, n.Position)
				case *tsEnumStmt:
					add(i, n.Name, false, true, n.Position)
				case *tsNamespaceStmt:
					add(i, n.Name, false, false, n.Position)
				case *tsImportEqualsStmt:
					add(i, n.Name, true, false, n.Position)
				}
			}
		}
		inside := countBindings(blockBodies(group))
		for _, n := range exportNames {
			e := exports[n]
			if inside[n] != e.count {
				p.bail(e.firstDecl, "an exported namespace member `"+n+"` that shares its name with another binding")
			}
			if e.enum && l.readsMember(list, n) {
				p.bail(e.firstDecl, "reading the exported enum `"+n+"` through its namespace")
			}
		}
		if len(p.errs) > 0 {
			return
		}
		for i, block := range group {
			set := map[string]bool{}
			for _, n := range exportNames {
				if e := exports[n]; e.variable || e.block != i {
					set[n] = true
				}
			}
			if len(set) == 0 {
				continue
			}
			l.checkEnumMemberClash(block.Body, set)
			if pos, ok := textMentions(&block.Body, set); ok {
				p.bail(pos, "a namespace export named in a destructuring pattern or a tag")
				return
			}
			r := &exprRewriter{hook: func(x ast.Expr, use exprUse) ast.Expr {
				id, ok := x.(*ast.Identifier)
				if !ok || !set[id.Name] {
					return nil
				}
				if e := exports[id.Name]; e.enum && e.block != i {
					p.bail(id.Position, "reading the exported enum `"+id.Name+"` from another namespace block")
				}
				ref := ast.Expr(&ast.MemberExpr{
					Position: id.Position,
					Object:   &ast.Identifier{Position: id.Position, Name: name},
					Property: &ast.Identifier{Position: id.Position, Name: id.Name},
				})
				if use == useCallee {
					ref = detached(ref)
				}
				return ref
			}}
			r.node(&block.Body)
		}
	}
}

// blockBodies gathers the statements of namespace blocks.
func blockBodies(blocks []*tsNamespaceStmt) *ast.Program {
	all := &ast.Program{}
	for _, b := range blocks {
		all.Body = append(all.Body, b.Body...)
	}
	return all
}

// readsMember reports `x.name.y` anywhere, which may read a member of the
// enum `name` through its namespace.
func (l *lowerer) readsMember(list []ast.Stmt, name string) bool {
	found := false
	walkAST(&struct{ S []ast.Stmt }{list}, func(node any) bool {
		if m, ok := node.(*ast.MemberExpr); ok {
			if inner, ok := m.Object.(*ast.MemberExpr); ok && !inner.Computed {
				if id, ok := inner.Property.(*ast.Identifier); ok && id.Name == name {
					found = true
				}
			}
		}
		return !found
	})
	return found
}

// walkNamespaceBody reports `this` and `return` used directly in a namespace
// body, which are not allowed there.
func walkNamespaceBody(body []ast.Stmt, p *Parser) {
	walkAST(&struct{ S []ast.Stmt }{body}, func(node any) bool {
		switch n := node.(type) {
		case *ast.ThisExpr:
			p.bail(n.Position, "`this` in a namespace body")
		case *ast.ArrowFn:
			return !n.Function
		case *ast.FnDecl, *ast.ClassDecl:
			return false
		}
		return true
	})
}

// checkEnumMemberClash reports an enum member named like a namespace export,
// since a bare use of it inside the enum means the member.
func (l *lowerer) checkEnumMemberClash(body []ast.Stmt, set map[string]bool) {
	walkAST(&struct{ S []ast.Stmt }{body}, func(node any) bool {
		if e, ok := node.(*tsEnumStmt); ok {
			for _, m := range e.Members {
				if set[m.Name] {
					l.p.bail(m.Position, "an enum member named like a namespace export")
				}
			}
		}
		return true
	})
}

// emit replaces the placeholders of a list with their JavaScript.
func (l *lowerer) emit(list *[]ast.Stmt, kind listKind, ns string) {
	p := l.p
	declared := map[string]bool{}
	var out []ast.Stmt
	changed := false
	for _, s := range *list {
		d, exported := unwrapDecl(s)
		if exp, ok := s.(*ast.ExportStmt); ok && exp.Default && isTSPlaceholder(exp.Declaration) {
			p.bail(exp.Position, "`export default` of this declaration")
			return
		}
		switch n := d.(type) {
		case *ast.FnDecl:
			declared[n.Name] = true
		case *ast.ClassDecl:
			declared[n.Name] = true
		case *tsEnumStmt:
			changed = true
			out = append(out, l.emitEnum(n, exported, kind, ns, declared)...)
			continue
		case *tsNamespaceStmt:
			changed = true
			out = append(out, l.emitNamespace(n, exported, kind, ns, declared)...)
			continue
		case *tsImportEqualsStmt:
			changed = true
			out = append(out, l.emitImportEquals(n, exported, kind, ns, *list)...)
			continue
		}
		if kind == listNamespace && exported {
			changed = true
			out = append(out, exportMember(d, ns)...)
			continue
		}
		out = append(out, s)
	}
	if changed {
		*list = out
	}
}

func namespaceMember(pos ast.Pos, ns, name string) ast.Expr {
	return &ast.MemberExpr{
		Position: pos,
		Object:   &ast.Identifier{Position: pos, Name: ns},
		Property: &ast.Identifier{Position: pos, Name: name},
	}
}

// exportMember lowers an exported declaration of the namespace ns.
func exportMember(d ast.Stmt, ns string) []ast.Stmt {
	name := ""
	switch n := d.(type) {
	case *ast.VarStmt:
		var out []ast.Stmt
		for _, decl := range n.Decls {
			if decl.Init != nil {
				out = append(out, assignStmt(n.Position, namespaceMember(n.Position, ns, decl.Name), decl.Init))
			}
		}
		return out
	case *ast.FnDecl:
		name = n.Name
	case *ast.ClassDecl:
		name = n.Name
	default:
		return []ast.Stmt{d}
	}
	return []ast.Stmt{d, assignStmt(d.Pos(), namespaceMember(d.Pos(), ns, name), &ast.Identifier{Position: d.Pos(), Name: name})}
}

// closureArg is the argument that creates or reuses the object a namespace or
// nested enum fills: `N || (N = {})`, or `N = ns.N || (ns.N = {})` when ns
// exports it.
func closureArg(pos ast.Pos, name, ns string, exported bool) ast.Expr {
	id := func() ast.Expr { return &ast.Identifier{Position: pos, Name: name} }
	slot := id
	if exported && ns != "" {
		slot = func() ast.Expr { return namespaceMember(pos, ns, name) }
	}
	arg := ast.Expr(&ast.BinaryExpr{Position: pos, Left: slot(), Op: "||",
		Right: &ast.BinaryExpr{Position: pos, Left: slot(), Op: "=", Right: &ast.ObjectExpr{Position: pos}}})
	if exported && ns != "" {
		arg = &ast.BinaryExpr{Position: pos, Left: id(), Op: "=", Right: arg}
	}
	return arg
}

func closureCall(pos ast.Pos, name string, body []ast.Stmt, arg ast.Expr) *ast.CallExpr {
	fn := &ast.ArrowFn{Position: pos, Params: []*ast.Param{{Position: pos, Name: name}}, Body: body}
	return &ast.CallExpr{Position: pos, Callee: fn, Args: []ast.Expr{arg}}
}

func declStmt(pos ast.Pos, kind ast.VarKind, name string, init ast.Expr) *ast.VarStmt {
	return &ast.VarStmt{Position: pos, Kind: kind, Decls: []*ast.VarDecl{{Name: name, Init: init}}}
}

func (l *lowerer) emitEnum(e *tsEnumStmt, exported bool, kind listKind, ns string, declared map[string]bool) []ast.Stmt {
	pos := e.Position
	var body []ast.Stmt
	for _, m := range e.Members {
		key := func() ast.Expr { return &ast.Literal{Position: m.Position, Kind: ast.StringLit, Value: m.Name} }
		slot := func(index ast.Expr) ast.Expr {
			return &ast.MemberExpr{Position: m.Position, Object: &ast.Identifier{Position: m.Position, Name: e.Name}, Property: index, Computed: true}
		}
		assign := &ast.BinaryExpr{Position: m.Position, Left: slot(key()), Op: "=", Right: m.Value}
		if knownString(m.Value) {
			body = append(body, &ast.ExprStmt{Position: m.Position, Expression: assign})
			continue
		}
		body = append(body, assignStmt(m.Position, slot(assign), key()))
	}
	if kind == listModule {
		body = append(body, &ast.ReturnStmt{Position: pos, Value: &ast.Identifier{Position: pos, Name: e.Name}})
		arg := &ast.BinaryExpr{Position: pos, Left: &ast.Identifier{Position: pos, Name: e.Name}, Op: "||", Right: &ast.ObjectExpr{Position: pos}}
		decl := ast.Stmt(declStmt(pos, ast.VarVar, e.Name, closureCall(pos, e.Name, body, arg)))
		// Only the first of merged declarations exports the name.
		first := !declared[e.Name]
		declared[e.Name] = true
		if exported && first {
			decl = &ast.ExportStmt{Position: pos, Declaration: decl}
		}
		return []ast.Stmt{decl}
	}
	if exported && kind != listNamespace {
		l.p.bail(pos, "exporting an enum from a block")
	}
	var out []ast.Stmt
	if !declared[e.Name] {
		declared[e.Name] = true
		out = append(out, declStmt(pos, ast.VarLet, e.Name, nil))
	}
	call := closureCall(pos, e.Name, body, closureArg(pos, e.Name, ns, exported))
	return append(out, &ast.ExprStmt{Position: pos, Expression: call})
}

func (l *lowerer) emitNamespace(n *tsNamespaceStmt, exported bool, kind listKind, ns string, declared map[string]bool) []ast.Stmt {
	pos := n.Position
	if kind == listBlock {
		l.p.bail(pos, "a namespace inside a block")
	}
	var out []ast.Stmt
	if !declared[n.Name] {
		declared[n.Name] = true
		varKind := ast.VarVar
		if kind != listModule {
			varKind = ast.VarLet
		}
		decl := ast.Stmt(declStmt(pos, varKind, n.Name, nil))
		if exported && kind == listModule {
			decl = &ast.ExportStmt{Position: pos, Declaration: decl}
		}
		out = append(out, decl)
	}
	call := closureCall(pos, n.Name, n.Body, closureArg(pos, n.Name, ns, exported))
	return append(out, &ast.ExprStmt{Position: pos, Expression: call})
}

func (l *lowerer) emitImportEquals(n *tsImportEqualsStmt, exported bool, kind listKind, ns string, list []ast.Stmt) []ast.Stmt {
	if kind == listBlock {
		l.p.bail(n.Position, "`import x =` inside a block")
		return nil
	}
	if !n.Require {
		root := n.Value
		for {
			m, ok := root.(*ast.MemberExpr)
			if !ok {
				break
			}
			root = m.Object
		}
		for _, s := range list {
			d, _ := unwrapDecl(s)
			if other, ok := d.(*tsImportEqualsStmt); ok && !other.Require {
				if id, ok := root.(*ast.Identifier); ok && id.Name == other.Name {
					l.p.bail(n.Position, "an `import x =` alias of another alias")
				}
			}
		}
	}
	switch {
	case exported && kind == listNamespace:
		return []ast.Stmt{assignStmt(n.Position, namespaceMember(n.Position, ns, n.Name), n.Value)}
	case exported:
		return []ast.Stmt{&ast.ExportStmt{Position: n.Position, Declaration: declStmt(n.Position, ast.VarConst, n.Name, n.Value)}}
	case !n.Require && !readsName(&struct{ S []ast.Stmt }{list}, n.Name):
		// An unused alias is dropped, and with it its reference to the target.
		l.p.erase(n.From, n.To)
		return nil
	}
	return []ast.Stmt{declStmt(n.Position, ast.VarConst, n.Name, n.Value)}
}

// readsName reports a reference to name below root.
func readsName(root any, name string) bool {
	found := false
	names := map[string]bool{name: true}
	if _, ok := textMentions(root, names); ok {
		return true
	}
	r := &exprRewriter{hook: func(x ast.Expr, _ exprUse) ast.Expr {
		if id, ok := x.(*ast.Identifier); ok && id.Name == name {
			found = true
		}
		return nil
	}}
	r.node(root)
	walkAST(root, func(node any) bool {
		if exp, ok := node.(*ast.ExportStmt); ok {
			if exp.Local == name {
				found = true
			}
			for _, s := range exp.Named {
				found = found || s.Local == name
			}
		}
		return !found
	})
	return found
}

// exportAssign lowers `export = value` to `module.exports = value`, which
// esbuild places at the end of the file.
func (l *lowerer) exportAssign(prog *ast.Program) {
	var assign *tsExportAssignStmt
	var body []ast.Stmt
	exports := false
	count := 0
	for _, s := range prog.Body {
		switch n := s.(type) {
		case *tsExportAssignStmt:
			assign = n
			count++
			continue
		case *ast.ExportStmt:
			exports = true
		}
		body = append(body, s)
	}
	if assign == nil {
		return
	}
	// Any other `export`, even of a type, makes esbuild treat the file as an
	// ES module and rename `module`.
	for i, t := range l.p.tokens {
		if t.Kind == lexer.Export && l.p.tokens[i+1].Kind != lexer.ASSIGN {
			exports = true
		}
	}
	if count > 1 || exports || l.binds["module"] > 0 {
		l.p.bail(assign.Position, "`export =` beside exports or a `module` binding")
		return
	}
	target := namespaceMember(assign.Position, "module", "exports")
	prog.Body = append(body, assignStmt(assign.Position, target, assign.Value))
}

// dropTypeExports removes exports of names the module only declares as types,
// as esbuild does: they have no value to export.
func (p *Parser) dropTypeExports(prog *ast.Program) {
	var bound map[string]bool
	hoisted := false
	add := func(n string) { bound[n] = true }
	vars := func(v *ast.VarStmt) {
		for _, d := range v.Decls {
			if d.IsDestructuring {
				patternNames(d.Target, add)
			} else {
				add(d.Name)
			}
		}
	}
	// isBound reports a module-level value binding.
	isBound := func(name string) bool {
		if bound == nil {
			bound = map[string]bool{}
			for _, s := range prog.Body {
				if exp, ok := s.(*ast.ExportStmt); ok && exp.Declaration != nil {
					s = exp.Declaration
				}
				switch n := s.(type) {
				case *ast.ImportStmt:
					add(n.Default)
					add(n.Namespace)
					for _, sp := range n.Named {
						add(sp.Local)
					}
				case *ast.VarStmt:
					vars(n)
				case *ast.FnDecl:
					add(n.Name)
				case *ast.ClassDecl:
					add(n.Name)
				}
			}
		}
		if bound[name] || hoisted {
			return bound[name]
		}
		// `var` declarations in nested blocks belong to the module too.
		hoisted = true
		walkAST(prog, func(node any) bool {
			switch n := node.(type) {
			case *ast.FnDecl, *ast.ArrowFn, *ast.ClassDecl:
				return false
			case *ast.VarStmt:
				if n.Kind == ast.VarVar {
					vars(n)
				}
			case *ast.ForInStmt:
				if n.Keyword == "var" {
					patternNames(n.Left, add)
				}
			}
			return true
		})
		return bound[name]
	}
	out := prog.Body[:0]
	for _, s := range prog.Body {
		exp, ok := s.(*ast.ExportStmt)
		if ok && exp.Declaration == nil && exp.ReexportSource == "" && !exp.StarReexport {
			switch {
			case exp.Default && exp.Local != "":
				if p.typeNames[exp.Local] && !isBound(exp.Local) {
					continue
				}
			case !exp.Default && len(exp.Named) > 0:
				var kept []ast.NamedExport
				for _, n := range exp.Named {
					if isBound(n.Local) {
						kept = append(kept, n)
					}
				}
				exp.Named = kept
			}
		}
		out = append(out, s)
	}
	prog.Body = out
}
