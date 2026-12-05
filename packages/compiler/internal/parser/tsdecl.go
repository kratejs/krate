package parser

import (
	"strconv"
	"strings"

	"github.com/kratejs/krate/packages/compiler/ast"
	"github.com/kratejs/krate/packages/compiler/internal/jsnum"
	"github.com/kratejs/krate/packages/compiler/internal/lexer"
)

// TypeScript syntax that only TypeScript mode parses: casts, `import x =`,
// `export =`, enums and namespaces. The declarations are held in placeholder
// statements until lowerTypeScript turns them into JavaScript.

type tsEnumStmt struct {
	*ast.EmptyStmt
	Name    string
	Members []*tsEnumMember
}

type tsEnumMember struct {
	Position ast.Pos
	Name     string
	Value    ast.Expr
}

type tsNamespaceStmt struct {
	*ast.EmptyStmt
	Name string
	Body []ast.Stmt
}

type tsImportEqualsStmt struct {
	*ast.EmptyStmt
	Name    string
	Value   ast.Expr
	Require bool
	// From and To are the declaration's token range.
	From, To int
}

type tsExportAssignStmt struct {
	*ast.EmptyStmt
	Value ast.Expr
}

type paramProp struct {
	name string
	pos  ast.Pos
}

func placeholder(t lexer.Token) *ast.EmptyStmt { return &ast.EmptyStmt{Position: tokPos(t)} }

// specifier is the text of a string kept as written, such as a module
// specifier. In TypeScript mode a single-quoted one is written with double
// quotes, as esbuild prints it.
func (p *Parser) specifier(t lexer.Token) string {
	v := t.Value
	if p.ts && len(v) > 1 && v[0] == '\'' && !strings.ContainsAny(v, "\"\\") {
		return "\"" + v[1:len(v)-1] + "\""
	}
	return v
}

// afterExportDefault reports a declaration whose first token is at index i
// and follows `export default`, where its name may be left out.
func (p *Parser) afterExportDefault(i int) bool {
	for i > 0 && (p.tokens[i].Kind == lexer.Function || p.tokens[i].Kind == lexer.Class_ ||
		p.tokens[i].Kind == lexer.Async || p.tokens[i].Value == "abstract") {
		i--
	}
	return i > 0 && p.tokens[i].Kind == lexer.Default_ && p.tokens[i-1].Kind == lexer.Export
}

// checkJSXAfterValue reports a tag on a new line directly after a value, which
// esbuild reads as a comparison.
func (p *Parser) checkJSXAfterValue(t lexer.Token) {
	if !p.ts || !t.NewlineBefore || p.pos == 0 {
		return
	}
	switch p.tokens[p.pos-1].Kind {
	case lexer.Identifier, lexer.Number, lexer.String, lexer.RBRACKET, lexer.TEMPLATE_END, tmplNoSub:
		p.errorAt(t, "a tag cannot follow a value without a `;`", "end the previous statement with `;`")
	}
}

// requireBody reports a function expression or object method without a body,
// which is only a signature in a declaration.
func (p *Parser) requireBody(at lexer.Token, hasBody bool) {
	if p.ts && !hasBody {
		p.errorAt(at, "expected a function body", "add `{ ... }`")
	}
}

// plainNumber rewrites separators and radix prefixes into plain decimal, as
// consumers of stripped TypeScript have always seen numbers.
func plainNumber(v string) string {
	if strings.IndexByte(v, '_') >= 0 {
		v = strings.ReplaceAll(v, "_", "")
	}
	if len(v) < 3 || v[0] != '0' || strings.HasSuffix(v, "n") {
		return v
	}
	base := 0
	switch v[1] {
	case 'x', 'X':
		base = 16
	case 'o', 'O':
		base = 8
	case 'b', 'B':
		base = 2
	default:
		return v
	}
	n, err := strconv.ParseUint(v[2:], base, 64)
	if err != nil || n > 1<<53 {
		return v
	}
	return strconv.FormatUint(n, 10)
}

// esbuild rewrites some expressions as it prints them, and what follows
// relies on it: an import specifier is only followed when it is a string.

// constantString is the value of a string literal or of a template without
// substitutions.
func constantString(e ast.Expr) (string, bool) {
	switch n := e.(type) {
	case *ast.Literal:
		return n.Value, n.Kind == ast.StringLit
	case *ast.TemplateExpr:
		if len(n.Parts) == 0 && len(n.Raw) == 1 {
			raw := strings.ReplaceAll(strings.ReplaceAll(n.Raw[0], "\r\n", "\n"), "\r", "\n")
			return unescapeJS(raw), true
		}
	}
	return "", false
}

// joinStrings is the one string `left + right` stands for, or nil. It also
// joins the strings ending a chain: `x + "a" + "b"` is `x + "ab"`.
func joinStrings(left, right ast.Expr) ast.Expr {
	if _, ok := constantString(right); !ok {
		return nil
	}
	if _, ok := constantString(left); ok {
		return joinConstants(left, right)
	}
	if chain, ok := left.(*ast.BinaryExpr); ok && chain.Op == "+" {
		if _, ok := constantString(chain.Right); ok {
			return &ast.BinaryExpr{Position: chain.Position, Left: chain.Left, Op: "+", Right: joinConstants(chain.Right, right)}
		}
	}
	return nil
}

// joinConstants concatenates two constant strings. The result is a template
// if either was written as one.
func joinConstants(a, b ast.Expr) ast.Expr {
	_, at := a.(*ast.TemplateExpr)
	_, bt := b.(*ast.TemplateExpr)
	if !at && !bt {
		x, _ := constantString(a)
		y, _ := constantString(b)
		return &ast.Literal{Position: a.Pos(), Kind: ast.StringLit, Value: x + y}
	}
	return &ast.TemplateExpr{Position: a.Pos(), Raw: []string{templateRaw(a) + templateRaw(b)}}
}

var templateEscapes = strings.NewReplacer("\\", "\\\\", "`", "\\`", "${", "\\${", "\r", "\\r")

// templateRaw is the text of a constant string inside a template.
func templateRaw(e ast.Expr) string {
	if t, ok := e.(*ast.TemplateExpr); ok {
		return t.Raw[0]
	}
	s, _ := constantString(e)
	return templateEscapes.Replace(s)
}

// rewriteImport writes `import(a ? "x" : "y")` as
// `a ? import("x") : import("y")` and a template specifier as a string, so
// every module imported is named by a string.
func rewriteImport(di *ast.DynamicImport) ast.Expr {
	if di.Options != nil && !staticImportOptions(di.Options) {
		return di
	}
	switch arg := di.Arg.(type) {
	case *ast.ConditionalExpr:
		branch := func(e ast.Expr) ast.Expr {
			return rewriteImport(&ast.DynamicImport{Position: di.Position, Arg: e, Options: di.Options})
		}
		return &ast.ConditionalExpr{Position: arg.Position, Test: arg.Test,
			Consequent: branch(arg.Consequent), Alternate: branch(arg.Alternate)}
	case *ast.TemplateExpr:
		if s, ok := constantString(arg); ok {
			di.Arg = &ast.Literal{Position: arg.Position, Kind: ast.StringLit, Value: s}
		}
	}
	return di
}

// staticImportOptions reports `{ with: { name: "value" } }`, which may be
// repeated for each branch of a conditional specifier.
func staticImportOptions(e ast.Expr) bool {
	outer, ok := e.(*ast.ObjectExpr)
	if !ok || len(outer.Properties) != 1 {
		return false
	}
	clause := outer.Properties[0]
	if clause.Spread || clause.Method || clause.Computed || clause.Key != "with" && clause.Key != "assert" {
		return false
	}
	inner, ok := clause.Value.(*ast.ObjectExpr)
	if !ok {
		return false
	}
	for _, prop := range inner.Properties {
		if prop.Spread || prop.Method || prop.Computed {
			return false
		}
		if lit, ok := prop.Value.(*ast.Literal); !ok || lit.Kind != ast.StringLit {
			return false
		}
	}
	return true
}

// unopenedGroup reports a `)` in a regular expression literal that closes no
// group, which esbuild rejects.
func unopenedGroup(re string) bool {
	depth, class := 0, false
	for i := 1; i < len(re); i++ {
		switch c := re[i]; {
		case c == '\\':
			i++
		case class:
			class = c != ']'
		case c == '[':
			class = true
		case c == '(':
			depth++
		case c == ')':
			if depth == 0 {
				return true
			}
			depth--
		case c == '/':
			return false
		}
	}
	return false
}

// numberKey is the property name a numeric key stands for, which is how
// esbuild writes it.
func numberKey(v string) string {
	if f, ok := numberValue(v); ok {
		return jsnum.ToString(f)
	}
	return plainNumber(v)
}

// genericArrowAllowed reports whether the `<` at token index i may open the
// type parameters of an arrow function. A .tsx file needs `<T,>`, `<T = X>`
// or `<T extends X>` to tell it from a tag.
func (p *Parser) genericArrowAllowed(i int) bool {
	if !p.ts || !p.tsx {
		return true
	}
	j := i + 1
	if p.tokens[j].Kind == lexer.Const_ {
		j++
	}
	if !isTSIdent(p.tokens[j]) {
		return false
	}
	switch p.tokens[j+1].Kind {
	case lexer.COMMA, lexer.ASSIGN:
		return true
	case lexer.Extends_:
		k := p.tokens[j+2].Kind
		return k != lexer.ASSIGN && k != lexer.GT && k != lexer.DIV
	}
	return false
}

// parseTSCast parses `<T>expr` and returns the expression.
func (p *Parser) parseTSCast() ast.Expr {
	if p.tsx || p.noAmbiguousLT {
		p.errWithMsg("`<Type>value` casts are not allowed in this file", "write `value as Type`")
		p.next()
		return nil
	}
	c, ok := p.scanType(p.adv(p.cursor()))
	if ok {
		c, ok = p.closeAngle(c)
	}
	if !ok {
		p.errWithMsg("unexpected `<`", "a `<` here must start a TypeScript type assertion")
		p.next()
		return nil
	}
	p.commitType(c)
	p.droppedTypes++
	value := p.parseUnary()
	if value == nil {
		p.errWithMsg("expected an expression after the type assertion", "")
	}
	return value
}

// skipTypeSpecifier skips a `type A as B` import or export specifier.
func (p *Parser) skipTypeSpecifier(imported bool) {
	from := p.pos
	p.next() // type
	name := p.next()
	if p.isContextual("as") {
		p.next()
		local := p.next()
		if p.ts && !isWordToken(local) && local.Kind != lexer.String {
			p.errorAt(local, "expected a name after `as`", "")
		}
	} else if p.ts && imported && !isTSIdent(name) {
		p.errorAt(name, "this name cannot be imported without `as`", "")
	}
	if p.ts && !isWordToken(name) && name.Kind != lexer.String {
		p.errorAt(name, "expected a name after `type`", "")
	}
	p.droppedTypes++
	p.erase(from, p.pos)
}

// skipTypeExport skips `export type { A } [from "x"]` and
// `export type * [as ns] from "x"`. The current token is `type`.
func (p *Parser) skipTypeExport() {
	from := p.pos
	p.next() // type
	needsSource := false
	if p.match(lexer.STAR) {
		needsSource = true
		if p.isContextual("as") {
			p.next()
			if t := p.next(); !isWordToken(t) && t.Kind != lexer.String {
				p.errorAt(t, "expected a name after `export type * as`", "")
			}
		}
	} else {
		p.parseExportSpecifiers()
	}
	if p.isContextual("from") {
		p.next()
		p.expect(lexer.String)
		var attrs []ast.ImportAttribute
		p.parseImportAttributes(&attrs)
	} else if needsSource {
		p.errWithMsg("expected `from` after `export type *`", "")
	}
	p.consumeSemicolon()
	p.droppedTypes++
	p.erase(from, p.pos)
}

// isImportEquals reports `import [type] name =` at the current token.
func (p *Parser) isImportEquals(typeOnly bool) bool {
	n := 1
	if typeOnly {
		n = 2
	}
	return isIdentifierToken(p.peekN(n)) && p.peekN(n+1) == lexer.ASSIGN
}

// parseImportEquals parses `import x = require("y")` and `import x = A.B`.
func (p *Parser) parseImportEquals(typeOnly bool) ast.Stmt {
	from := p.pos
	start := p.next() // import
	if typeOnly {
		p.next()
	}
	if !p.identOK() {
		p.errWithMsg("expected a name after `import`", "")
	}
	name := p.next()
	p.checkBindingName(name)
	p.next() // `=`
	stmt := &tsImportEqualsStmt{EmptyStmt: placeholder(start), Name: name.Value, From: from}
	switch {
	case p.isContextual("require") && p.peekN(1) == lexer.LPAREN:
		callee := p.next()
		p.next()
		arg := p.expect(lexer.String)
		p.expect(lexer.RPAREN)
		stmt.Require = true
		stmt.Value = &ast.CallExpr{
			Position: tokPos(callee),
			Callee:   &ast.Identifier{Position: tokPos(callee), Name: "require"},
			Args:     []ast.Expr{&ast.Literal{Position: tokPos(arg), Kind: ast.StringLit, Value: decodeStringToken(arg.Value)}},
		}
	case isIdentifierToken(p.kind()):
		t := p.next()
		stmt.Value = &ast.Identifier{Position: tokPos(t), Name: t.Value}
		for p.match(lexer.DOT) {
			if !isWordKind(p.kind()) {
				p.errWithMsg("expected a name after `.`", "")
				break
			}
			m := p.next()
			stmt.Value = &ast.MemberExpr{Position: stmt.Value.Pos(), Object: stmt.Value, Property: &ast.Identifier{Position: tokPos(m), Name: m.Value}}
		}
	default:
		p.errWithMsg("expected `require(...)` or a qualified name after `=`", "")
	}
	p.consumeSemicolon()
	stmt.To = p.pos
	p.droppedTypes++
	if typeOnly || p.ambient > 0 {
		p.erase(from, p.pos)
		return nil
	}
	p.declare(name, name.Value, declLexical)
	p.lower = true
	return stmt
}

// parseExportAssign parses `export = value`. The current token is `=`.
func (p *Parser) parseExportAssign(start lexer.Token) ast.Stmt {
	p.next()
	if p.inNamespace {
		p.errorAt(start, "`export =` is not allowed in a namespace", "")
	}
	value := p.mustAssign()
	p.consumeSemicolon()
	p.droppedTypes++
	if p.ambient > 0 {
		return nil
	}
	p.lower = true
	return &tsExportAssignStmt{EmptyStmt: placeholder(start), Value: value}
}

// parseTSEnum parses `[const] enum Name { ... }`.
func (p *Parser) parseTSEnum() ast.Stmt {
	from := p.pos
	start := p.tok()
	p.match(lexer.Const_)
	p.expect(lexer.Enum_)
	if !isTSIdent(p.tok()) {
		p.errWithMsg("expected an enum name, got "+describe(p.tok()), "")
		return nil
	}
	name := p.next()
	p.checkBindingName(name)
	stmt := &tsEnumStmt{EmptyStmt: placeholder(start), Name: name.Value}
	p.expect(lexer.LBRACE)
	seen := map[string]bool{}
	for p.kind() != lexer.RBRACE && p.kind() != lexer.EOF {
		t := p.tok()
		m := &tsEnumMember{Position: tokPos(t)}
		switch {
		case t.Kind == lexer.String:
			m.Name = decodeStringToken(t.Value)
		case isWordToken(t):
			m.Name = t.Value
		default:
			p.errWithMsg("expected an enum member name, got "+describe(t), "")
			p.skipTo(lexer.RBRACE)
			continue
		}
		if seen[m.Name] {
			p.errorAt(t, "duplicate enum member `"+m.Name+"`", "rename one of the members")
		}
		seen[m.Name] = true
		p.erase(p.pos, p.pos+1)
		p.next()
		if p.match(lexer.ASSIGN) {
			saved := p.saveFnContext()
			p.inFunction, p.inAsync, p.inGenerator, p.inNamespace = false, false, false, true
			m.Value = p.parseAssignAllowIn()
			p.restoreFnContext(saved)
			if m.Value == nil {
				p.errWithMsg("expected a value after `=`", "")
			}
		}
		stmt.Members = append(stmt.Members, m)
		if !p.match(lexer.COMMA) {
			break
		}
	}
	p.expect(lexer.RBRACE)
	p.droppedTypes++
	if p.ambient > 0 {
		p.erase(from, p.pos)
		return nil
	}
	p.lower = true
	return stmt
}

// parseTSNamespace parses a `namespace` or `module` block. It returns nil for
// one that declares only types.
func (p *Parser) parseTSNamespace() ast.Stmt {
	from := p.pos
	start := p.next() // namespace / module / global
	p.droppedTypes++
	if p.kind() == lexer.String {
		if p.ambient == 0 {
			p.errWithMsg("a module with a string name must be declared with `declare`", "")
		}
		p.next()
		if p.kind() == lexer.LBRACE {
			p.ambientBlock()
		} else {
			p.consumeSemicolon()
		}
		p.erase(from, p.pos)
		return nil
	}
	var names []lexer.Token
	for {
		if !isTSIdent(p.tok()) {
			p.errWithMsg("expected a namespace name, got "+describe(p.tok()), "")
			return nil
		}
		names = append(names, p.next())
		if !p.match(lexer.DOT) {
			break
		}
	}
	if p.ambient > 0 {
		p.ambientBlock()
		p.erase(from, p.pos)
		return nil
	}
	body := p.parseNamespaceBody()
	if len(body) == 0 {
		p.recordTypeName(names[0].Value)
		p.erase(from, p.pos)
		return nil
	}
	p.lower = true
	var ns *tsNamespaceStmt
	for i := len(names) - 1; i >= 0; i-- {
		if ns != nil {
			body = []ast.Stmt{&ast.ExportStmt{Position: ns.Position, Declaration: ns}}
		}
		at := start
		if i > 0 {
			at = names[i]
		}
		ns = &tsNamespaceStmt{EmptyStmt: placeholder(at), Name: names[i].Value, Body: body}
	}
	return ns
}

func (p *Parser) parseNamespaceBody() []ast.Stmt {
	open := p.tok()
	if !p.match(lexer.LBRACE) {
		p.expect(lexer.LBRACE)
		return nil
	}
	saved := p.saveFnContext()
	p.inNamespace, p.inFunction, p.inAsync, p.inGenerator = true, false, false, false
	p.labels, p.breakable, p.loops = nil, 0, 0
	p.pushScope(true)
	var body []ast.Stmt
	semi := false
	for p.kind() != lexer.RBRACE && p.kind() != lexer.EOF {
		pos := p.pos
		semi = semi || p.kind() == lexer.SEMI
		if st := p.parseStmt(stmtTop); st != nil {
			body = append(body, st)
		}
		if p.pos == pos {
			p.unexpected()
			p.next()
		}
	}
	p.popScope()
	p.restoreFnContext(saved)
	p.expect(lexer.RBRACE)
	for _, st := range body {
		switch s := st.(type) {
		case *ast.ImportStmt:
			p.errAtPos(s.Position, "import declarations are not allowed in a namespace", "")
		case *ast.ExportStmt:
			if s.Default || s.Declaration == nil {
				p.errAtPos(s.Position, "only declarations can be exported from a namespace", "")
			}
		}
	}
	if len(body) == 0 && semi {
		p.errorAt(open, "a namespace holding only `;` is not supported", "")
	}
	return body
}
