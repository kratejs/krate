package tsstrip

import (
	"github.com/kratejs/krate/packages/compiler/ast"
	"github.com/kratejs/krate/packages/compiler/internal/lexer"
)

// elideTypeOnlyImports removes the import bindings of a TypeScript module that
// only type positions refer to, as tsc and esbuild do without
// verbatimModuleSyntax: `import { Metadata } from "..."` used only in
// `const m: Metadata` must not ask the target for a runtime Metadata export.
//
// A binding is removed when the source mentions it outside import declarations
// but the code left without types (used) does not. A binding the
// source never mentions is kept, so an import that is only there for its side
// effects or for Krate's own rewrites stays as written. An import declaration
// left with no bindings is removed, as TypeScript does.
func elideTypeOnlyImports(prog *ast.Program, path, orig string, value *nameRefs) {
	if prog == nil {
		return
	}
	hasImports := false
	for _, stmt := range prog.Body {
		if imp, ok := stmt.(*ast.ImportStmt); ok && (imp.Default != "" || imp.Namespace != "" || len(imp.Named) > 0) {
			hasImports = true
			break
		}
	}
	if !hasImports {
		return
	}
	used := value.names
	if value.jsx {
		// Classic JSX runtimes reference React implicitly.
		used["React"] = true
	}
	var mentioned map[string]bool
	typeOnly := func(name string) bool {
		if name == "" || used[name] {
			return false
		}
		if mentioned == nil {
			mentioned = referencedNames(lexer.ForFile(path, orig).Tokenize()).names
		}
		return mentioned[name]
	}
	body := prog.Body[:0]
	for _, stmt := range prog.Body {
		imp, ok := stmt.(*ast.ImportStmt)
		if !ok {
			body = append(body, stmt)
			continue
		}
		before := len(imp.Named)
		if imp.Default != "" {
			before++
		}
		if imp.Namespace != "" {
			before++
		}
		if before == 0 {
			body = append(body, stmt)
			continue
		}
		removed := 0
		if typeOnly(imp.Default) {
			imp.Default = ""
			removed++
		}
		if typeOnly(imp.Namespace) {
			imp.Namespace = ""
			removed++
		}
		named := imp.Named[:0]
		for _, n := range imp.Named {
			local := n.Local
			if local == "" {
				local = n.Remote
			}
			if typeOnly(local) {
				removed++
				continue
			}
			named = append(named, n)
		}
		imp.Named = named
		if removed == before {
			continue
		}
		body = append(body, stmt)
	}
	prog.Body = body
}

// nameRefs is the spelling of every name-like token outside import
// declarations, and whether the code has JSX. It over-approximates references
// (a property key counts too), which only keeps a binding.
type nameRefs struct {
	names map[string]bool
	jsx   bool
}

func referencedNames(toks []lexer.Token) *nameRefs {
	names := map[string]bool{}
	jsx := false
	next := func(i int) int {
		for i++; i < len(toks) && toks[i].Kind == lexer.Whitespace; i++ {
		}
		return i
	}
	for i := 0; i < len(toks); i++ {
		t := toks[i]
		switch t.Kind {
		case lexer.Whitespace, lexer.String, lexer.Number, lexer.Regexp, lexer.JSXText,
			lexer.TEMPLATE_START, lexer.TEMPLATE_MID, lexer.TEMPLATE_END, lexer.Error, lexer.EOF:
			continue
		case lexer.LT:
			if t.JSX {
				jsx = true
			}
			continue
		case lexer.Import:
			// A declaration runs to its source string; import() and
			// import.meta are expressions.
			if j := next(i); j < len(toks) && toks[j].Kind != lexer.LPAREN && toks[j].Kind != lexer.DOT {
				// A string inside the braces names an export, not the module.
				depth := 0
				for i = j; i < len(toks) && toks[i].Kind != lexer.EOF && (depth > 0 || toks[i].Kind != lexer.String); i++ {
					switch toks[i].Kind {
					case lexer.LBRACE:
						depth++
					case lexer.RBRACE:
						depth--
					}
				}
				continue
			}
		}
		if t.Value != "" {
			names[t.Value] = true
		}
	}
	return &nameRefs{names: names, jsx: jsx}
}
