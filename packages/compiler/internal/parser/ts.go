package parser

import (
	"path/filepath"
	"strings"

	"github.com/kratejs/krate/packages/compiler/ast"
	"github.com/kratejs/krate/packages/compiler/internal/lexer"
)

// tsState holds what TypeScript mode tracks while parsing.
type tsState struct {
	// erased marks tokens that are type syntax or import declarations, so they
	// are not references to a value.
	erased []bool
	// typeNames are the module-level names declared only as types.
	typeNames map[string]bool
	// noSuffix is one past the token index at which an `as` expression ended
	// before a token that may not extend it.
	noSuffix int
	// ambient counts enclosing `declare` contexts.
	ambient int
	// allowParamProps is set for the parameter list of a constructor, and
	// paramProps holds the parameter properties found in it.
	allowParamProps bool
	paramProps      []paramProp
	// lower is set when the tree holds constructs to lower after parsing.
	lower bool
	// patterns holds the tokens behind each pattern kept as text.
	patterns map[*string]tokenSpan
	// shadowedImports overrides the value references of import names that
	// renaming removed from some places.
	shadowedImports map[string]bool
}

type tokenSpan struct{ from, to int }

// keepPattern records the tokens from `from` that *text was built from.
func (p *Parser) keepPattern(text *string, from int) {
	if !p.ts {
		return
	}
	if p.patterns == nil {
		p.patterns = map[*string]tokenSpan{}
	}
	p.patterns[text] = tokenSpan{from, p.pos}
}

// EnableTypeScript parses the file named path as TypeScript, the way esbuild
// does: type syntax is checked against esbuild's grammar and left out of the
// tree, and constructs with runtime meaning (enums, namespaces, parameter
// properties, `export =`, `import x =`) are lowered to JavaScript.
//
// Anything the parser cannot reproduce faithfully is reported as an error, so
// a caller can fall back to esbuild. It must be called before ParseProgram.
func (p *Parser) EnableTypeScript(path string) {
	p.ts = true
	ext := strings.ToLower(filepath.Ext(path))
	p.tsx = ext == ".tsx"
	p.noAmbiguousLT = ext == ".mts" || ext == ".cts"
}

// ValueReferences returns the spelling of every name-like token outside type
// syntax and import declarations, and whether the code has JSX. It
// over-approximates references (a property key counts too). It is only
// meaningful in TypeScript mode, after ParseProgram.
func (p *Parser) ValueReferences() (names map[string]bool, jsx bool) {
	names = map[string]bool{}
	for i, t := range p.tokens {
		if p.isErased(i) {
			continue
		}
		switch t.Kind {
		case lexer.String, lexer.Number, lexer.Regexp, lexer.JSXText,
			lexer.TEMPLATE_START, lexer.TEMPLATE_MID, lexer.TEMPLATE_END, tmplNoSub, lexer.Error, lexer.EOF:
			continue
		case lexer.LT:
			jsx = jsx || t.JSX
			continue
		}
		if t.Value != "" {
			names[t.Value] = true
		}
	}
	for name, spelled := range p.shadowedImports {
		names[name] = spelled
	}
	return names, jsx
}

func (p *Parser) isErased(i int) bool { return p.erased != nil && p.erased[i] }

// erase marks the tokens [from, to) as not being value code.
func (p *Parser) erase(from, to int) {
	if !p.ts || from >= to {
		return
	}
	if p.erased == nil {
		p.erased = make([]bool, len(p.tokens))
	}
	for i := max(from, 0); i < to && i < len(p.erased); i++ {
		p.erased[i] = true
	}
}

// hasModuleSyntax reports a top-level import or export declaration, which
// makes a TypeScript file an ES module and so strict mode code.
func (p *Parser) hasModuleSyntax() bool {
	for i := 0; i < len(p.tokens); i++ {
		switch p.tokens[i].Kind {
		case lexer.LBRACE, lexer.LPAREN, lexer.LBRACKET:
			if m := p.pair[i]; m > i {
				i = m
			}
		case lexer.Export:
			if i == 0 || p.tokens[i-1].Kind != lexer.DOT {
				return true
			}
		case lexer.Import:
			if k := p.tokens[i+1].Kind; k != lexer.LPAREN && k != lexer.DOT && (i == 0 || p.tokens[i-1].Kind != lexer.DOT) {
				return true
			}
		}
	}
	return false
}

// commitType moves past a scanned type, which is not value code.
func (p *Parser) commitType(c tcur) {
	from := p.pos
	p.applyCursor(c)
	p.erase(from, p.pos)
}

// skipType skips a type at the current position, reporting an error if no
// type is found.
func (p *Parser) skipType() {
	c, ok := p.scanType(p.cursor())
	if !ok {
		p.typeError()
		return
	}
	p.commitType(c)
}

func (p *Parser) typeError() {
	p.errWithMsg("expected a type, got "+describe(p.tok()), "")
}

// skipTypeAnnotation skips `: Type` at the current position.
func (p *Parser) skipTypeAnnotation() {
	if p.kind() != lexer.COLON {
		return
	}
	p.skipMark()
	p.skipType()
}

// skipMark consumes a token that is only type syntax, such as the `:` of an
// annotation, `?` on an optional parameter or a member modifier.
func (p *Parser) skipMark() lexer.Token {
	p.erase(p.pos, p.pos+1)
	p.droppedTypes++
	return p.next()
}

func (p *Parser) skipOptionalTypeAnnotation() {
	if p.kind() == lexer.COLON {
		p.skipTypeAnnotation()
	}
}

// skipReturnType skips a function return type annotation.
func (p *Parser) skipReturnType() {
	if p.kind() != lexer.COLON {
		return
	}
	p.skipMark()
	c, ok := p.scanReturnType(p.cursor())
	if !ok {
		p.typeError()
		return
	}
	p.commitType(c)
}

// skipTypeParams skips `<T, U extends X = Y>` if present. flags says which
// modifiers the position allows.
func (p *Parser) skipTypeParams(flags typeParamFlags) {
	if p.kind() != lexer.LT || p.tok().JSX {
		return
	}
	c, res, ok := p.scanOptionalTypeParams(p.cursor(), flags)
	if !ok || res == noTypeParams {
		p.errWithMsg("malformed type parameter list", "")
		p.next()
		return
	}
	p.droppedTypes++
	p.commitType(c)
}

// skipTypeArgs skips `<A, B>` if the current token starts a type argument
// list, and reports whether it did.
func (p *Parser) skipTypeArgs() bool {
	if p.kind() != lexer.LT || p.tok().JSX {
		return false
	}
	c, ok := p.scanTypeArgs(p.cursor())
	if !ok {
		return false
	}
	p.droppedTypes++
	p.commitType(c)
	return true
}

// recordTypeName notes a module-level declaration that only names a type.
func (p *Parser) recordTypeName(name string) {
	if !p.ts || p.ambient > 0 || p.scope == nil || p.scope.parent != nil {
		return
	}
	if p.typeNames == nil {
		p.typeNames = map[string]bool{}
	}
	p.typeNames[name] = true
}

// skipTypeAliasDecl skips `type Name<T> = Type;`.
func (p *Parser) skipTypeAliasDecl() ast.Stmt {
	from := p.pos
	p.next() // type
	if p.ts && !isTSIdent(p.tok()) {
		p.errWithMsg("expected a type name, got "+describe(p.tok()), "")
	}
	p.recordTypeName(p.next().Value)
	p.droppedTypes++
	if p.kind() == lexer.LT {
		if c, _, ok := p.scanOptionalTypeParams(p.cursor(), allowVarianceModifiers|allowEmptyTypeParams); ok {
			p.applyCursor(c)
		}
	}
	if !p.match(lexer.ASSIGN) {
		p.errWithMsg("expected `=` in type alias", "")
		p.skipToStatementEnd()
		return nil
	}
	p.skipType()
	p.consumeSemicolon()
	p.erase(from, p.pos)
	return nil
}

// skipInterfaceDecl skips `interface Name<T> extends A, B { ... }`.
func (p *Parser) skipInterfaceDecl() ast.Stmt {
	from := p.pos
	p.next() // interface
	p.droppedTypes++
	if p.ts && !isTSIdent(p.tok()) {
		p.errWithMsg("expected an interface name, got "+describe(p.tok()), "")
	}
	if isWordKind(p.kind()) {
		p.recordTypeName(p.next().Value)
	}
	if p.kind() == lexer.LT {
		if c, _, ok := p.scanOptionalTypeParams(p.cursor(), allowVarianceModifiers|allowEmptyTypeParams); ok {
			p.applyCursor(c)
		}
	}
	for p.match(lexer.Extends_) || p.kind() == lexer.Implements_ && p.match(lexer.Implements_) {
		for {
			p.skipType()
			if !p.match(lexer.COMMA) {
				break
			}
		}
	}
	if p.kind() != lexer.LBRACE {
		p.errWithMsg("expected `{` to start the interface body", "")
		return nil
	}
	if !p.ts {
		p.skipBalanced()
		return nil
	}
	c, ok := p.scanObjectType(p.cursor())
	if !ok {
		p.errWithMsg("invalid interface body", "")
		p.skipBalanced()
		return nil
	}
	p.applyCursor(c)
	p.erase(from, p.pos)
	return nil
}

// skipDeclare skips an ambient `declare ...` declaration (type-only).
func (p *Parser) skipDeclare() ast.Stmt {
	if p.ts {
		return p.tsDeclare()
	}
	return p.skipDeclareLoose()
}

// tsDeclare parses the declaration after `declare` in an ambient context and
// drops it.
func (p *Parser) tsDeclare() ast.Stmt {
	from := p.pos
	p.next() // declare
	p.droppedTypes++
	if p.isContextual("global") && p.peekN(1) == lexer.LBRACE {
		p.next()
		p.ambientBlock()
		p.erase(from, p.pos)
		return nil
	}
	switch {
	case p.kind() == lexer.Var_, p.kind() == lexer.Const_, p.kind() == lexer.Let_, p.kind() == lexer.Function,
		p.kind() == lexer.Async && p.peekN(1) == lexer.Function, p.kind() == lexer.Class_,
		p.isContextual("abstract") && p.peekN(1) == lexer.Class_, p.kind() == lexer.Enum_,
		p.kind() == lexer.Interface_, p.kind() == lexer.Type_, p.kind() == lexer.Namespace_,
		p.isContextual("module"):
	default:
		p.errWithMsg("`declare` must be followed by a declaration", "")
		return nil
	}
	value := p.kind() == lexer.Var_ || p.kind() == lexer.Let_ || p.kind() == lexer.Const_ && p.peekN(1) != lexer.Enum_
	if value && p.inNamespace && p.pos > 1 && p.tokens[p.pos-2].Kind == lexer.Export {
		p.errWithMsg("`export declare` of a variable in a namespace is not supported", "")
	}
	p.ambient++
	p.pushScope(true)
	if value {
		p.parseVarStmt(true)
	} else {
		p.parseStmt(stmtTop)
	}
	p.popScope()
	p.ambient--
	p.erase(from, p.pos)
	return nil
}

// ambientBlock parses a `{ ... }` body of declarations and drops it.
func (p *Parser) ambientBlock() {
	if !p.match(lexer.LBRACE) {
		p.expect(lexer.LBRACE)
		return
	}
	p.ambient++
	p.pushScope(true)
	for p.kind() != lexer.RBRACE && p.kind() != lexer.EOF {
		pos := p.pos
		p.parseStmt(stmtTop)
		if p.pos == pos {
			p.unexpected()
			p.next()
		}
	}
	p.popScope()
	p.ambient--
	p.expect(lexer.RBRACE)
}
