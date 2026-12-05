package parser

import (
	"strings"

	"github.com/kratejs/krate/packages/compiler/internal/lexer"
)

// The TypeScript type grammar, scanned without building an AST. It follows the
// type skipper of esbuild (internal/js_parser/ts_parser.go) so that the same
// text is read as a type, and the same text is rejected, whether a file is
// parsed directly or stripped by esbuild first.
//
// The scanner works on a cursor (token index plus the number of `>` characters
// already consumed from that token) so a compound token such as `>>`, `>>>`,
// `>=` or `>>=` can close nested type-argument lists: `Map<string, Set<string>>`
// ends in one `>>`. When a skip finishes inside such a token, the token is
// split in place.

type tcur struct {
	i int // token index
	k int // `>` characters already consumed from tokens[i]
}

func (p *Parser) cursor() tcur { return tcur{i: p.pos} }

// rest returns the unconsumed text of the token under c.
func (p *Parser) rest(c tcur) string {
	return p.tokens[c.i].Value[c.k:]
}

// vkind returns the kind of the (possibly partial) token under c.
func (p *Parser) vkind(c tcur) lexer.Kind {
	if c.k == 0 {
		return p.tokens[c.i].Kind
	}
	return gtKind(p.rest(c))
}

func gtKind(s string) lexer.Kind {
	switch s {
	case ">":
		return lexer.GT
	case ">>":
		return lexer.SHR
	case ">>>":
		return lexer.USHIFT_RIGHT
	case ">=":
		return lexer.GTE
	case ">>=":
		return lexer.SHR_ASSIGN
	case ">>>=":
		return lexer.USHR_ASSIGN
	case "=":
		return lexer.ASSIGN
	}
	return lexer.Error
}

func (p *Parser) adv(c tcur) tcur {
	if c.i < len(p.tokens)-1 {
		return tcur{i: c.i + 1}
	}
	return tcur{i: c.i}
}

func (p *Parser) vtok(c tcur) lexer.Token { return p.tokens[c.i] }

// newlineAt reports a line break before the token under c.
func (p *Parser) newlineAt(c tcur) bool { return c.k == 0 && p.tokens[c.i].NewlineBefore }

// wordAtCur reports that the token under c is exactly the contextual word w.
func (p *Parser) wordAtCur(c tcur, w string) bool {
	t := p.tokens[c.i]
	return c.k == 0 && t.Value == w && isWordKind(t.Kind) && !t.Escaped
}

// isTSIdent reports a token that is an identifier in the TypeScript grammar:
// any word that is not a reserved word, and not a private name.
func isTSIdent(t lexer.Token) bool {
	return isWordToken(t) && !reservedWords[t.Value]
}

// closeAngle consumes one `>` at c.
func (p *Parser) closeAngle(c tcur) (tcur, bool) {
	r := p.rest(c)
	if len(r) == 0 || r[0] != '>' {
		return c, false
	}
	if len(r) == 1 {
		return p.adv(c), true
	}
	return tcur{i: c.i, k: c.k + 1}, true
}

// applyCursor moves the parser to c, splitting a partially consumed token.
func (p *Parser) applyCursor(c tcur) {
	if c.k > 0 {
		t := p.tokens[c.i]
		r := t.Value[c.k:]
		t.Kind = gtKind(r)
		t.Value = r
		t.Offset += c.k
		t.Col += c.k
		t.NewlineBefore = false
		p.tokens[c.i] = t
	}
	p.pos = c.i
}

// expectKind consumes a token of kind k at c.
func (p *Parser) expectKind(c tcur, k lexer.Kind) (tcur, bool) {
	if p.vkind(c) != k {
		return c, false
	}
	return p.adv(c), true
}

// typeLevel is the binding strength of the type operator being parsed.
type typeLevel int

const (
	levelLowest typeLevel = iota
	levelUnion
	levelIntersection
	levelPrefix
)

type typeFlags uint8

const (
	flagReturnType typeFlags = 1 << iota
	flagIndexSignature
	flagTupleLabels
	flagNoConditional
)

type scanResult struct {
	end tcur
	ok  bool
}

// scanType scans one type starting at c (without consuming it).
func (p *Parser) scanType(c tcur) (tcur, bool) { return p.scanTypeAt(c, levelLowest, 0) }

// scanReturnType scans a return type, which also allows `asserts x` forms.
func (p *Parser) scanReturnType(c tcur) (tcur, bool) {
	return p.scanTypeAt(c, levelLowest, flagReturnType)
}

func (p *Parser) scanTypeAt(c tcur, level typeLevel, flags typeFlags) (tcur, bool) {
	p.enter()
	defer p.leave()
	// Backtracking rescans text; the budget stops input built to nest it.
	if p.typeSteps++; p.typeSteps > 64*len(p.tokens)+4096 {
		return c, false
	}
	c, done, ok := p.scanTypePrefix(c, level, flags)
	if !ok || done {
		return c, ok
	}
	for {
		switch p.vkind(c) {
		case lexer.BIT_OR:
			if level >= levelUnion {
				return c, true
			}
			if c, ok = p.scanTypeAt(p.adv(c), levelUnion, flags); !ok {
				return c, false
			}
		case lexer.BIT_AND:
			if level >= levelIntersection {
				return c, true
			}
			if c, ok = p.scanTypeAt(p.adv(c), levelIntersection, flags); !ok {
				return c, false
			}
		case lexer.NOT:
			if p.newlineAt(c) {
				return c, true
			}
			c = p.adv(c)
		case lexer.DOT:
			c = p.adv(c)
			if !isWordToken(p.vtok(c)) {
				return c, false
			}
			c = p.adv(c)
			if !p.newlineAt(c) {
				if c, _, ok = p.scanOptionalTypeArgs(c); !ok {
					return c, false
				}
			}
		case lexer.LBRACKET:
			if p.newlineAt(c) {
				return c, true
			}
			c = p.adv(c)
			if p.vkind(c) != lexer.RBRACKET {
				if c, ok = p.scanType(c); !ok {
					return c, false
				}
			}
			if c, ok = p.expectKind(c, lexer.RBRACKET); !ok {
				return c, false
			}
		case lexer.Extends_:
			if p.newlineAt(c) || flags&flagNoConditional != 0 {
				return c, true
			}
			if c, ok = p.scanTypeAt(p.adv(c), levelLowest, flagNoConditional); !ok {
				return c, false
			}
			if c, ok = p.expectKind(c, lexer.QUEST); !ok {
				return c, false
			}
			if c, ok = p.scanType(c); !ok {
				return c, false
			}
			if c, ok = p.expectKind(c, lexer.COLON); !ok {
				return c, false
			}
			if c, ok = p.scanType(c); !ok {
				return c, false
			}
		default:
			return c, true
		}
	}
}

// scanTypePrefix scans the operand a type starts with. done means the type is
// complete and takes no suffix.
func (p *Parser) scanTypePrefix(c tcur, level typeLevel, flags typeFlags) (end tcur, done, ok bool) {
	for {
		if c.k != 0 {
			return c, false, false
		}
		t := p.vtok(c)
		label := func(n tcur) bool {
			k := p.vkind(n)
			return flags&flagTupleLabels != 0 && (k == lexer.COLON || k == lexer.QUEST)
		}
		switch t.Kind {
		case lexer.Number, lexer.String, tmplNoSub, lexer.True, lexer.False, lexer.Null_, lexer.Void_:
			return p.adv(c), false, true
		case lexer.Const_:
			c = p.adv(c)
			return c, false, !(flags&flagTupleLabels != 0 && p.vkind(c) == lexer.COLON)
		case lexer.This_:
			c = p.adv(c)
			if p.wordAtCur(c, "is") && !p.newlineAt(c) {
				c, ok = p.scanType(p.adv(c))
				return c, true, ok
			}
			return c, false, true
		case lexer.MINUS:
			c, ok = p.expectKind(p.adv(c), lexer.Number)
			return c, false, ok
		case lexer.BIT_AND:
			return c, false, true
		case lexer.BIT_OR:
			c = p.adv(c)
			continue
		case lexer.Import:
			c = p.adv(c)
			if label(c) {
				return c, true, true
			}
			if c, ok = p.expectKind(c, lexer.LPAREN); !ok {
				return c, false, false
			}
			if c, ok = p.expectKind(c, lexer.String); !ok {
				return c, false, false
			}
			if p.vkind(c) == lexer.COMMA {
				if c, ok = p.scanObjectType(p.adv(c)); !ok {
					return c, false, false
				}
				if p.vkind(c) == lexer.COMMA {
					c = p.adv(c)
				}
			}
			c, ok = p.expectKind(c, lexer.RPAREN)
			return c, false, ok
		case lexer.New_:
			c = p.adv(c)
			if label(c) {
				return c, true, true
			}
			if c, _, ok = p.scanOptionalTypeParams(c, allowConstModifier); !ok {
				return c, false, false
			}
			c, ok = p.scanParenOrFnType(c)
			return c, false, ok
		case lexer.LT:
			if t.JSX {
				return c, false, false
			}
			if c, _, ok = p.scanOptionalTypeParams(c, allowConstModifier); !ok {
				return c, false, false
			}
			c, ok = p.scanParenOrFnType(c)
			return c, false, ok
		case lexer.LPAREN:
			c, ok = p.scanParenOrFnType(c)
			return c, false, ok
		case lexer.Typeof_:
			c = p.adv(c)
			if label(c) {
				return c, true, true
			}
			if p.vkind(c) == lexer.Import {
				continue
			}
			if c.k != 0 || !isWordToken(p.vtok(c)) {
				return c, false, false
			}
			c = p.adv(c)
			for p.vkind(c) == lexer.DOT {
				c = p.adv(c)
				if !isWordKind(p.vkind(c)) {
					return c, false, false
				}
				c = p.adv(c)
			}
			if !p.newlineAt(c) {
				if c, _, ok = p.scanOptionalTypeArgs(c); !ok {
					return c, false, false
				}
			}
			return c, false, true
		case lexer.LBRACKET:
			c, ok = p.scanTupleType(c)
			return c, false, ok
		case lexer.LBRACE:
			c, ok = p.scanObjectType(c)
			return c, false, ok
		case lexer.TEMPLATE_START:
			for {
				if c, ok = p.scanType(p.adv(c)); !ok {
					return c, false, false
				}
				switch p.vkind(c) {
				case lexer.TEMPLATE_MID:
					continue
				case lexer.TEMPLATE_END:
					return p.adv(c), false, true
				}
				return c, false, false
			}
		}
		if !isTSIdent(t) {
			if flags&flagTupleLabels != 0 && isWordKind(t.Kind) {
				// `[function: string]` is the one reserved word allowed as a label.
				c = p.adv(c)
				k := p.vkind(c)
				return c, true, t.Kind == lexer.Function && (k == lexer.COLON || k == lexer.QUEST)
			}
			return c, false, false
		}
		checkTypeArgs := true
		switch t.Value {
		case "keyof", "readonly", "infer":
			c = p.adv(c)
			k := p.vkind(c)
			if (k != lexer.COLON && k != lexer.QUEST && k != lexer.In_) || flags&(flagIndexSignature|flagTupleLabels) == 0 {
				if t.Value != "infer" {
					c, ok = p.scanTypeAt(c, levelPrefix, 0)
					if !ok {
						return c, false, false
					}
				} else {
					if !isTSIdent(p.vtok(c)) || c.k != 0 {
						return c, false, false
					}
					c = p.adv(c)
					if p.vkind(c) == lexer.Extends_ {
						c = p.scanInferConstraint(c, flags)
					}
				}
			}
			return c, false, true
		case "unique":
			c = p.adv(c)
			if p.wordAtCur(c, "symbol") {
				return p.adv(c), false, true
			}
		case "abstract":
			c = p.adv(c)
			if p.vkind(c) == lexer.New_ {
				continue
			}
		case "asserts":
			c = p.adv(c)
			if n := p.vtok(c); flags&flagReturnType != 0 && !p.newlineAt(c) && (isTSIdent(n) || n.Kind == lexer.This_) {
				c = p.adv(c)
			}
		case "any", "never", "unknown", "undefined", "object", "number", "string", "boolean", "bigint", "symbol":
			c = p.adv(c)
			checkTypeArgs = false
		default:
			c = p.adv(c)
		}
		if p.wordAtCur(c, "is") && !p.newlineAt(c) {
			c, ok = p.scanType(p.adv(c))
			return c, true, ok
		}
		if checkTypeArgs && !p.newlineAt(c) {
			if c, _, ok = p.scanOptionalTypeArgs(c); !ok {
				return c, false, false
			}
		}
		return c, false, true
	}
}

// scanInferConstraint skips `extends C` after `infer U` when it is a
// constraint rather than the start of a conditional type.
func (p *Parser) scanInferConstraint(c tcur, flags typeFlags) tcur {
	end, ok := p.scanTypeAt(p.adv(c), levelPrefix, flagNoConditional)
	if !ok || flags&flagNoConditional == 0 && p.vkind(end) == lexer.QUEST {
		return c
	}
	return end
}

func (p *Parser) scanTupleType(c tcur) (tcur, bool) {
	c = p.adv(c) // `[`
	var ok bool
	for p.vkind(c) != lexer.RBRACKET {
		if p.vkind(c) == lexer.SPREAD {
			c = p.adv(c)
		}
		if c, ok = p.scanTypeAt(c, levelLowest, flagTupleLabels); !ok {
			return c, false
		}
		if p.vkind(c) == lexer.QUEST {
			c = p.adv(c)
		}
		if p.vkind(c) == lexer.COLON {
			if c, ok = p.scanType(p.adv(c)); !ok {
				return c, false
			}
		}
		if p.vkind(c) != lexer.COMMA {
			break
		}
		c = p.adv(c)
	}
	return p.expectKind(c, lexer.RBRACKET)
}

// scanObjectType scans `{ ... }`: an object, interface or mapped type body.
func (p *Parser) scanObjectType(c tcur) (tcur, bool) {
	p.enter()
	defer p.leave()
	c, ok := p.expectKind(c, lexer.LBRACE)
	if !ok {
		return c, false
	}
	for p.vkind(c) != lexer.RBRACE {
		if k := p.vkind(c); k == lexer.PLUS || k == lexer.MINUS {
			c = p.adv(c)
		}
		// Modifiers and the property name.
		found := false
		for k := p.vkind(c); isWordToken(p.vtok(c)) && c.k == 0 || k == lexer.String || k == lexer.Number; k = p.vkind(c) {
			c = p.adv(c)
			found = true
		}
		if p.vkind(c) == lexer.LBRACKET {
			// Index signature, mapped type or computed property.
			if c, ok = p.scanTypeAt(p.adv(c), levelLowest, flagIndexSignature); !ok {
				return c, false
			}
			switch {
			case p.vkind(c) == lexer.COLON:
				if c, ok = p.scanType(p.adv(c)); !ok {
					return c, false
				}
			case p.vkind(c) == lexer.In_:
				if c, ok = p.scanType(p.adv(c)); !ok {
					return c, false
				}
				if p.vkind(c) == lexer.As {
					if c, ok = p.scanType(p.adv(c)); !ok {
						return c, false
					}
				}
			}
			if c, ok = p.expectKind(c, lexer.RBRACKET); !ok {
				return c, false
			}
			if k := p.vkind(c); k == lexer.PLUS || k == lexer.MINUS {
				c = p.adv(c)
			}
			found = true
		}
		if k := p.vkind(c); found && (k == lexer.QUEST || k == lexer.NOT) {
			c = p.adv(c)
		}
		if c, _, ok = p.scanOptionalTypeParams(c, allowConstModifier); !ok {
			return c, false
		}
		switch p.vkind(c) {
		case lexer.COLON:
			if !found {
				return c, false
			}
			if c, ok = p.scanType(p.adv(c)); !ok {
				return c, false
			}
		case lexer.LPAREN:
			if c, ok = p.scanFnTypeArgs(c); !ok {
				return c, false
			}
			if p.vkind(c) == lexer.COLON {
				if c, ok = p.scanReturnType(p.adv(c)); !ok {
					return c, false
				}
			}
		default:
			if !found {
				return c, false
			}
		}
		switch p.vkind(c) {
		case lexer.RBRACE:
		case lexer.COMMA, lexer.SEMI:
			c = p.adv(c)
		default:
			if !p.newlineAt(c) {
				return c, false
			}
		}
	}
	return p.adv(c), true
}

// scanTypeBinding scans the name or pattern of a parameter in a function type.
func (p *Parser) scanTypeBinding(c tcur) (tcur, bool) {
	p.enter()
	defer p.leave()
	var ok bool
	switch t := p.vtok(c); {
	case c.k != 0:
		return c, false
	case t.Kind == lexer.This_ || isTSIdent(t):
		return p.adv(c), true
	case t.Kind == lexer.LBRACKET:
		c = p.adv(c)
		for p.vkind(c) == lexer.COMMA {
			c = p.adv(c)
		}
		for p.vkind(c) != lexer.RBRACKET {
			if p.vkind(c) == lexer.SPREAD {
				c = p.adv(c)
			}
			if c, ok = p.scanTypeBinding(c); !ok {
				return c, false
			}
			if p.vkind(c) != lexer.COMMA {
				break
			}
			c = p.adv(c)
		}
		return p.expectKind(c, lexer.RBRACKET)
	case t.Kind == lexer.LBRACE:
		c = p.adv(c)
		for p.vkind(c) != lexer.RBRACE {
			found := false
			switch n := p.vtok(c); {
			case n.Kind == lexer.SPREAD:
				c = p.adv(c)
				if !isTSIdent(p.vtok(c)) {
					return c, false
				}
				found = true
				c = p.adv(c)
			case isTSIdent(n):
				found = true
				c = p.adv(c)
			case n.Kind == lexer.String || n.Kind == lexer.Number || isWordToken(n):
				c = p.adv(c)
			default:
				return c, false
			}
			if p.vkind(c) == lexer.COLON || !found {
				if c, ok = p.expectKind(c, lexer.COLON); !ok {
					return c, false
				}
				if c, ok = p.scanTypeBinding(c); !ok {
					return c, false
				}
			}
			if p.vkind(c) != lexer.COMMA {
				break
			}
			c = p.adv(c)
		}
		return p.expectKind(c, lexer.RBRACE)
	}
	return c, false
}

// scanFnTypeArgs scans the parameter list of a function type or signature.
func (p *Parser) scanFnTypeArgs(c tcur) (tcur, bool) {
	c, ok := p.expectKind(c, lexer.LPAREN)
	if !ok {
		return c, false
	}
	for p.vkind(c) != lexer.RPAREN {
		if p.vkind(c) == lexer.SPREAD {
			c = p.adv(c)
		}
		if c, ok = p.scanTypeBinding(c); !ok {
			return c, false
		}
		if p.vkind(c) == lexer.QUEST {
			c = p.adv(c)
		}
		if p.vkind(c) == lexer.COLON {
			if c, ok = p.scanType(p.adv(c)); !ok {
				return c, false
			}
		}
		if p.vkind(c) != lexer.COMMA {
			break
		}
		c = p.adv(c)
	}
	return p.expectKind(c, lexer.RPAREN)
}

// scanParenOrFnType scans `(A) => B` or a parenthesized type `(A)`.
func (p *Parser) scanParenOrFnType(c tcur) (tcur, bool) {
	if p.vkind(c) != lexer.LPAREN {
		return c, false
	}
	if r, ok := p.parenTypeMemo[c.i]; ok {
		return r.end, r.ok
	}
	end, ok := p.scanParenOrFnTypeAt(c)
	if p.parenTypeMemo == nil {
		p.parenTypeMemo = map[int]scanResult{}
	}
	p.parenTypeMemo[c.i] = scanResult{end, ok}
	return end, ok
}

func (p *Parser) scanParenOrFnTypeAt(c tcur) (tcur, bool) {
	if end, ok := p.scanFnTypeArgs(c); ok && p.vkind(end) == lexer.ARROW {
		return p.scanReturnType(p.adv(end))
	}
	end, ok := p.scanType(p.adv(c))
	if !ok {
		return end, false
	}
	return p.expectKind(end, lexer.RPAREN)
}

// scanOptionalTypeArgs scans `<A, B>` in a type context if present.
func (p *Parser) scanOptionalTypeArgs(c tcur) (end tcur, skipped, ok bool) {
	if k := p.vkind(c); p.ts && !p.newlineAt(c) && (k == lexer.SHL || k == lexer.LTE || k == lexer.SHL_ASSIGN) {
		// esbuild splits these tokens here; leave it the file.
		return c, false, false
	}
	if p.vkind(c) != lexer.LT || c.k == 0 && p.vtok(c).JSX {
		return c, false, true
	}
	end, ok = p.scanTypeArgs(c)
	return end, true, ok
}

// scanTypeArgs scans `<A, B>` starting at the `<`. Results are memoized per
// start token so speculative scans (`a < b < c ...`) stay linear.
func (p *Parser) scanTypeArgs(c tcur) (tcur, bool) {
	if p.vkind(c) != lexer.LT || c.k != 0 {
		return c, false
	}
	if r, ok := p.typeArgsMemo[c.i]; ok {
		return r.end, r.ok
	}
	end, ok := p.scanTypeArgsAt(c, false)
	if p.typeArgsMemo == nil {
		p.typeArgsMemo = map[int]scanResult{}
	}
	p.typeArgsMemo[c.i] = scanResult{end, ok}
	return end, ok
}

// scanTypeArgsAt scans a type argument list. exact requires the closing token
// to be a lone `>`, as TypeScript does in expression position, where
// `x < y >= z` is not a type argument list.
func (p *Parser) scanTypeArgsAt(c tcur, exact bool) (tcur, bool) {
	c = p.adv(c)
	for {
		var ok bool
		if c, ok = p.scanType(c); !ok {
			return c, false
		}
		if p.vkind(c) != lexer.COMMA {
			break
		}
		c = p.adv(c)
		// A trailing comma.
		if r := p.rest(c); !p.ts && len(r) > 0 && r[0] == '>' {
			break
		}
	}
	if exact && p.rest(c) != ">" {
		return c, false
	}
	return p.closeAngle(c)
}

type typeParamFlags uint8

const (
	allowVarianceModifiers typeParamFlags = 1 << iota
	allowConstModifier
	allowEmptyTypeParams
)

type typeParamsResult int

const (
	noTypeParams typeParamsResult = iota
	couldBeTypeCast
	definitelyTypeParams
)

// scanTypeParams scans `<const T extends X = Y, ...>` starting at the `<`.
func (p *Parser) scanTypeParams(c tcur) (tcur, bool) {
	end, res, ok := p.scanOptionalTypeParams(c, allowConstModifier|allowVarianceModifiers)
	return end, ok && res != noTypeParams
}

func (p *Parser) scanOptionalTypeParams(c tcur, flags typeParamFlags) (tcur, typeParamsResult, bool) {
	if p.vkind(c) != lexer.LT || c.k != 0 || p.vtok(c).JSX {
		return c, noTypeParams, true
	}
	c = p.adv(c)
	result := couldBeTypeCast
	if flags&allowEmptyTypeParams != 0 && p.vkind(c) == lexer.GT {
		return p.adv(c), definitelyTypeParams, true
	}
	for {
		hasIn, hasOut, needName := false, false, true
		invalid := false
		for {
			switch {
			case p.vkind(c) == lexer.Const_:
				invalid = invalid || flags&allowConstModifier == 0
				result = definitelyTypeParams
				c = p.adv(c)
				needName = true
				continue
			case p.vkind(c) == lexer.In_:
				invalid = invalid || flags&allowVarianceModifiers == 0 || hasIn || hasOut
				c = p.adv(c)
				hasIn, needName = true, true
				continue
			case p.wordAtCur(c, "out"):
				invalid = invalid || flags&allowVarianceModifiers == 0
				c = p.adv(c)
				if !invalid && hasOut && (p.vkind(c) == lexer.In_ || isTSIdent(p.vtok(c))) {
					invalid = true
				}
				hasOut, needName = true, false
				continue
			}
			break
		}
		if invalid {
			return c, result, false
		}
		if named := c.k == 0 && isTSIdent(p.vtok(c)); named {
			c = p.adv(c)
		} else if needName {
			return c, result, false
		}
		var ok bool
		if p.vkind(c) == lexer.Extends_ {
			result = definitelyTypeParams
			if c, ok = p.scanType(p.adv(c)); !ok {
				return c, result, false
			}
		}
		if p.vkind(c) == lexer.ASSIGN {
			result = definitelyTypeParams
			if c, ok = p.scanType(p.adv(c)); !ok {
				return c, result, false
			}
		}
		if p.vkind(c) != lexer.COMMA {
			break
		}
		c = p.adv(c)
		if r := p.rest(c); len(r) > 0 && r[0] == '>' {
			result = definitelyTypeParams
			break
		}
	}
	end, ok := p.closeAngle(c)
	return end, result, ok
}

// typeArgsInExpression scans `f<T>` in a TypeScript expression: the list must
// be followed by a token that rules out reading the `<` as a comparison.
func (p *Parser) typeArgsInExpression() (tcur, bool) {
	c := p.cursor()
	if p.vkind(c) != lexer.LT {
		return c, false
	}
	end, ok := p.scanTypeArgsAt(c, true)
	if !ok || end.k != 0 || !p.canFollowTypeArgs(end) {
		return c, false
	}
	return end, true
}

// canFollowTypeArgs is TypeScript's canFollowTypeArgumentsInExpression.
func (p *Parser) canFollowTypeArgs(c tcur) bool {
	switch p.vkind(c) {
	case lexer.LPAREN, lexer.TEMPLATE_START, tmplNoSub:
		return true
	case lexer.LT, lexer.GT, lexer.PLUS, lexer.MINUS, lexer.GTE, lexer.SHR, lexer.SHR_ASSIGN,
		lexer.USHIFT_RIGHT, lexer.USHR_ASSIGN:
		return false
	}
	return p.newlineAt(c) || p.isTSBinaryOperator(c) || !p.isTSStartOfExpression(c)
}

func (p *Parser) isTSBinaryOperator(c tcur) bool {
	k := p.vkind(c)
	if k == lexer.As || p.wordAtCur(c, "satisfies") {
		return true
	}
	if k == lexer.In_ {
		return !p.noIn
	}
	prec, _ := binaryOp(k)
	return prec != 0
}

func (p *Parser) isTSStartOfExpression(c tcur) bool {
	t := p.vtok(c)
	switch p.vkind(c) {
	case lexer.This_, lexer.Super_, lexer.Null_, lexer.True, lexer.False, lexer.Number, lexer.String,
		tmplNoSub, lexer.TEMPLATE_START, lexer.LPAREN, lexer.LBRACKET, lexer.LBRACE, lexer.Function,
		lexer.Class_, lexer.New_, lexer.DIV, lexer.DIV_ASSIGN, lexer.Regexp, lexer.PLUS, lexer.MINUS,
		lexer.BIT_NOT, lexer.NOT, lexer.Delete_, lexer.Typeof_, lexer.Void_, lexer.INC, lexer.DEC,
		lexer.LT, lexer.AT:
		return true
	case lexer.Import:
		k := p.vkind(p.adv(c))
		return k == lexer.LPAREN || k == lexer.LT || k == lexer.DOT
	case lexer.Await_, lexer.Yield_:
		return true
	}
	if c.k == 0 && strings.HasPrefix(t.Value, "#") {
		return true
	}
	return p.isTSBinaryOperator(c) || c.k == 0 && isTSIdent(t)
}
