package parser

import (
	"fmt"
	"strconv"
	"strings"
	"unicode"
	"unicode/utf8"

	"github.com/kratejs/krate/packages/compiler/ast"
)

// Renaming of shadowed bindings.
//
// esbuild renames every nested binding whose name is already taken by an
// enclosing scope or by a global the file reads (`(c) => c` beside a module
// level `c` is printed `(c2) => c2`). Code downstream has only ever seen
// TypeScript sources that way and resolves names without tracking scopes, so
// TypeScript mode renames the same bindings, in the same way.

type symbol struct {
	name    string
	renamed string
}

type bindScope struct {
	parent   *bindScope
	function bool // a function body, or the module: `var` stops here
	// params is set on a function body scope: its parameter scope.
	params   *bindScope
	names    map[string]*symbol
	members  []*symbol
	children []*bindScope
}

func newScope(parent *bindScope) *bindScope {
	s := &bindScope{parent: parent}
	if parent != nil {
		parent.children = append(parent.children, s)
	}
	return s
}

func (s *bindScope) own(name string) *symbol {
	sym := s.names[name]
	if sym == nil {
		sym = &symbol{name: name}
		if s.names == nil {
			s.names = map[string]*symbol{}
		}
		s.names[name] = sym
		s.members = append(s.members, sym)
	}
	return sym
}

// declSite is a place that spells a binding's name.
type declSite struct {
	sym *symbol
	set func(string)
}

// refSite is a place that reads a binding: an identifier node, or else
// whatever set writes.
type refSite struct {
	scope *bindScope
	name  string
	id    *ast.Identifier
	set   func(string)
}

type renamer struct {
	p     *Parser
	decls []declSite
	refs  []refSite
	// after holds updates that read the names once they are final.
	after []func()
	// identifiers maps the source offset of a renamed identifier to its new
	// spelling, for patterns kept as text.
	identifiers map[int]string
	// receivers counts the enclosing functions and classes that bind `this`.
	receivers int
	module    bool
}

// renameShadowed renames bindings the way esbuild does when it prints them.
func (p *Parser) renameShadowed(prog *ast.Program) {
	r := &renamer{p: p, module: p.hasModuleSyntax()}
	root := newScope(nil)
	root.function = true
	r.stmts(prog.Body, root)

	// Names no scope declares are globals, which nothing may be renamed to.
	taken := map[string]int{}
	for name := range reservedWords {
		taken[name] = 1
	}
	for name := range strictReserved {
		taken[name] = 1
	}
	found := make([]*symbol, len(r.refs))
	for i, ref := range r.refs {
		var sym *symbol
		for s := ref.scope; s != nil && sym == nil; s = s.parent {
			sym = s.names[ref.name]
		}
		if sym == nil {
			taken[ref.name] = 1
		}
		found[i] = sym
	}
	changed := false
	for _, sym := range root.members {
		taken[sym.name] = 1
	}
	var assign func(s *bindScope, outer *nameScope)
	assign = func(s *bindScope, outer *nameScope) {
		if len(s.members) > 0 {
			inner := &nameScope{parent: outer, counts: map[string]int{}}
			for _, sym := range s.members {
				if name := inner.unused(sym.name); name != sym.name {
					sym.renamed = name
					changed = true
				}
			}
			outer = inner
		}
		for _, child := range s.children {
			assign(child, outer)
		}
	}
	top := &nameScope{counts: taken}
	// Each name re-exported from another module also takes a name.
	for _, st := range prog.Body {
		if exp, ok := st.(*ast.ExportStmt); ok {
			for _, n := range exp.ReexportNamed {
				top.unused(n.Local)
			}
			if exp.Namespace != "" {
				top.unused(exp.Namespace)
			}
		}
	}
	for _, child := range root.children {
		assign(child, top)
	}
	if changed {
		for _, d := range r.decls {
			if d.sym.renamed != "" {
				d.set(d.sym.renamed)
			}
		}
		for i, sym := range found {
			switch {
			case sym == nil || sym.renamed == "":
			case r.refs[i].id != nil:
				r.set(r.refs[i].id, sym.renamed)
			default:
				r.refs[i].set(sym.renamed)
			}
		}
	}
	for _, f := range r.after {
		f()
	}
	if changed {
		p.noteShadowedImports(prog, root)
	}
}

// noteShadowedImports records, for each import binding whose name a renamed
// binding also had, whether the renamed tree still spells the name. The tokens
// alone would count the renamed ones.
func (p *Parser) noteShadowedImports(prog *ast.Program, root *bindScope) {
	imported := map[string]bool{}
	for _, st := range prog.Body {
		if imp, ok := st.(*ast.ImportStmt); ok {
			imported[imp.Default] = true
			imported[imp.Namespace] = true
			for _, n := range imp.Named {
				imported[n.Local] = true
			}
		}
	}
	delete(imported, "")
	if len(imported) == 0 {
		return
	}
	shadowed := map[string]bool{}
	var walk func(s *bindScope)
	walk = func(s *bindScope) {
		for _, sym := range s.members {
			if sym.renamed != "" && imported[sym.name] {
				shadowed[sym.name] = false
			}
		}
		for _, c := range s.children {
			walk(c)
		}
	}
	walk(root)
	if len(shadowed) == 0 {
		return
	}
	mention := func(words ...string) {
		for _, w := range words {
			if _, ok := shadowed[w]; ok {
				shadowed[w] = true
			}
		}
	}
	walkAST(prog, func(node any) bool {
		switch n := node.(type) {
		case *ast.ImportStmt:
			return false
		case *ast.Identifier:
			mention(n.Name)
		case *ast.ClassMember:
			if !n.KeyQuoted && !n.Computed {
				mention(n.Name)
			}
		case *ast.ObjectProp:
			if !n.KeyQuoted && !n.Computed {
				mention(n.Key)
			}
		case *ast.JSXAttr:
			mention(n.Name)
		case *ast.JSXOpening:
			mention(strings.Split(n.Name, ".")...)
		case *ast.ExportStmt:
			mention(n.Local)
			for _, s := range n.Named {
				mention(s.Local, s.Remote)
			}
		case *ast.VarDecl:
			mention(n.Name)
			mention(wordRe.FindAllString(n.Pattern, -1)...)
		case *ast.Param:
			mention(n.Name)
			mention(wordRe.FindAllString(n.Pattern, -1)...)
		}
		return true
	})
	p.shadowedImports = shadowed
}

type nameScope struct {
	parent *nameScope
	counts map[string]int
}

func (n *nameScope) use(name string) (used, here bool) {
	for s := n; s != nil; s = s.parent {
		if _, ok := s.counts[name]; ok {
			return true, s == n
		}
	}
	return false, false
}

// unused picks name, or name followed by the first free number from 2, and
// marks it taken.
func (n *nameScope) unused(name string) string {
	if used, here := n.use(name); used {
		tries := 1
		if here {
			tries = n.counts[name]
		}
		prefix := name
		for {
			tries++
			name = prefix + strconv.Itoa(tries)
			if used, _ := n.use(name); !used {
				if here {
					n.counts[prefix] = tries
				}
				break
			}
		}
	}
	n.counts[name] = 1
	return name
}

func (r *renamer) declare(s *bindScope, name string, hoist bool, set func(string)) {
	if name == "" {
		return
	}
	var sym *symbol
	if hoist {
		// `var` belongs to the enclosing function, and joins a parameter of
		// the same name.
		for !s.function {
			if s.names[name] != nil {
				r.p.bail(ast.Pos{}, "a `var` that crosses a binding of the same name")
				return
			}
			s = s.parent
		}
		if s.params != nil {
			sym = s.params.names[name]
		}
	}
	if sym == nil {
		sym = s.own(name)
	}
	r.decls = append(r.decls, declSite{sym, set})
}

func (r *renamer) ref(s *bindScope, name string, set func(string)) {
	r.addRef(refSite{scope: s, name: name, set: set})
}

func (r *renamer) identifier(s *bindScope, id *ast.Identifier) {
	r.addRef(refSite{scope: s, name: id.Name, id: id})
}

func (r *renamer) addRef(site refSite) {
	switch name := site.name; {
	case name == "" || name == "super" || name == "this" || name[0] == '#':
		return
	case name == "arguments":
		// Inside a function it is the implicit object.
		for t := site.scope; t != nil && t.names[name] == nil; t = t.parent {
			if t.function {
				return
			}
		}
	}
	r.refs = append(r.refs, site)
}

func (r *renamer) set(id *ast.Identifier, name string) {
	id.Name = name
	if r.identifiers == nil {
		r.identifiers = map[int]string{}
	}
	r.identifiers[id.Position.Offset] = name
}

// pattern declares the names a binding pattern binds.
func (r *renamer) pattern(e ast.Expr, s *bindScope, hoist bool) {
	switch n := e.(type) {
	case nil:
	case *ast.Identifier:
		r.declare(s, n.Name, hoist, func(name string) { r.set(n, name) })
	case *ast.ObjectExpr:
		for _, prop := range n.Properties {
			r.expr(prop.KeyExpr, s)
			r.pattern(prop.Value, s, hoist)
			r.unshorthand(prop)
		}
	case *ast.ArrayExpr:
		for _, el := range n.Elements {
			r.pattern(el, s, hoist)
		}
	case *ast.BinaryExpr:
		r.pattern(n.Left, s, hoist)
		r.expr(n.Right, s)
	case *ast.UnaryExpr:
		r.pattern(n.Arg, s, hoist)
	default:
		r.expr(e, s)
	}
}

// unshorthand writes `{ a }` as `{ a: a2 }` when its value was renamed.
func (r *renamer) unshorthand(prop *ast.ObjectProp) {
	if !prop.Shorthand {
		return
	}
	value := prop.Value
	if b, ok := value.(*ast.BinaryExpr); ok {
		value = b.Left
	}
	if id, ok := value.(*ast.Identifier); ok {
		r.after = append(r.after, func() { prop.Shorthand = id.Name == prop.Key })
	}
}

// text rewrites a pattern kept as source text once its names are final.
func (r *renamer) text(dst *string) {
	r.after = append(r.after, func() {
		span, ok := r.p.patterns[dst]
		if !ok || r.identifiers == nil {
			return
		}
		repl := map[int]string{}
		for i := span.from; i < span.to; i++ {
			t := r.p.tokens[i]
			name, ok := r.identifiers[t.Offset]
			if !ok || name == t.Value {
				continue
			}
			// A shorthand property keeps its key.
			if i > span.from {
				before, after := r.p.tokens[i-1].Value, r.p.tokens[i+1].Value
				if (before == "{" || before == ",") && (after == "," || after == "}" || after == "=") && r.p.inObjectPattern(i) {
					name = t.Value + ":" + name
				}
			}
			repl[i] = name
		}
		if len(repl) > 0 {
			*dst = r.p.tokenTextWith(span.from, span.to, repl)
		}
	})
}

// inObjectPattern reports that the innermost bracket around token i is `{`.
func (p *Parser) inObjectPattern(i int) bool {
	for j := i - 1; j >= 0; j-- {
		if m := p.pair[j]; m > i {
			return p.tokens[j].Value == "{"
		}
	}
	return false
}

func (r *renamer) stmts(list []ast.Stmt, s *bindScope) {
	for _, st := range list {
		r.stmt(st, s)
	}
}

// block walks a statement list that has a scope of its own.
func (r *renamer) block(list []ast.Stmt, s *bindScope) {
	if len(list) > 0 {
		r.stmts(list, newScope(s))
	}
}

func (r *renamer) variables(v *ast.VarStmt, s *bindScope) {
	hoist := v.Kind == ast.VarVar
	for _, d := range v.Decls {
		if d.IsDestructuring {
			r.pattern(d.Target, s, hoist)
			r.text(&d.Pattern)
			r.after = append(r.after, func() {
				names := d.Names[:0]
				patternNames(d.Target, func(n string) { names = append(names, n) })
				d.Names = names
				if obj, ok := d.Target.(*ast.ObjectExpr); ok {
					renameRest(d, obj.Properties)
				} else if arr, ok := d.Target.(*ast.ArrayExpr); ok && len(arr.Elements) > 0 {
					if u, ok := arr.Elements[len(arr.Elements)-1].(*ast.UnaryExpr); ok && u.Op == "..." {
						if id, ok := u.Arg.(*ast.Identifier); ok {
							d.RestName = id.Name
						}
					}
				}
			})
		} else {
			r.declare(s, d.Name, hoist, func(n string) { d.Name = n })
		}
		r.expr(d.Init, s)
	}
}

func renameRest(d *ast.VarDecl, props []*ast.ObjectProp) {
	if len(props) == 0 || !props[len(props)-1].Spread {
		return
	}
	if id, ok := props[len(props)-1].Value.(*ast.Identifier); ok {
		d.RestName = id.Name
	}
}

// function walks a function: its parameters, then its body. self is the
// function expression whose own name its scope declares.
func (r *renamer) function(self *ast.ArrowFn, params []*ast.Param, body []ast.Stmt, s *bindScope) {
	args := newScope(s)
	args.function = true
	if self != nil && self.Name != "" {
		r.declare(args, self.Name, false, func(name string) { self.Name = name })
		for _, prm := range params {
			if prm.Name == self.Name {
				r.p.bail(self.Position, "a parameter named like its function expression")
			}
		}
	}
	for _, prm := range params {
		if prm.Target != nil {
			r.pattern(prm.Target, args, false)
			r.text(&prm.Pattern)
		} else {
			r.declare(args, prm.Name, false, func(n string) { prm.Name = n })
		}
		r.expr(prm.Default, args)
	}
	inner := newScope(args)
	inner.function = true
	inner.params = args
	r.stmts(body, inner)
}

func (r *renamer) class(c *ast.ClassDecl, s *bindScope) {
	r.expr(c.SuperClass, s)
	for _, m := range c.Members {
		r.expr(m.KeyExpr, s)
		r.receivers++
		r.expr(m.Init, s)
		switch m.Kind {
		case ast.ClassStaticBlock:
			r.function(nil, nil, m.Body, s)
		case ast.ClassField, ast.ClassAccessor:
		default:
			r.function(nil, m.Params, m.Body, s)
		}
		r.receivers--
	}
}

func (r *renamer) stmt(st ast.Stmt, s *bindScope) {
	switch n := st.(type) {
	case nil, *ast.BreakStmt, *ast.ContinueStmt, *ast.EmptyStmt, *ast.DebuggerStmt:
	case *ast.ExprStmt:
		r.expr(n.Expression, s)
	case *ast.VarStmt:
		r.variables(n, s)
	case *ast.ReturnStmt:
		r.expr(n.Value, s)
	case *ast.ThrowStmt:
		r.expr(n.Value, s)
	case *ast.FnDecl:
		if !s.function {
			// esbuild turns a function in a block into a `let`.
			r.p.bail(n.Position, "a function declaration inside a block")
		}
		r.declare(s, n.Name, false, func(name string) { n.Name = name })
		r.receivers++
		r.function(nil, n.Params, n.Body, s)
		r.receivers--
	case *ast.ClassDecl:
		r.declare(s, n.Name, false, func(name string) { n.Name = name })
		r.class(n, s)
	case *ast.ImportStmt:
		r.declare(s, n.Default, false, func(name string) { n.Default = name })
		r.declare(s, n.Namespace, false, func(name string) { n.Namespace = name })
		for i := range n.Named {
			r.declare(s, n.Named[i].Local, false, func(name string) { n.Named[i].Local = name })
		}
	case *ast.ExportStmt:
		if n.Declaration != nil {
			r.stmt(n.Declaration, s)
		}
		if n.ReexportSource == "" && !n.StarReexport {
			if n.Declaration == nil {
				r.ref(s, n.Local, func(name string) { n.Local = name })
			}
			for i := range n.Named {
				r.ref(s, n.Named[i].Local, func(name string) { n.Named[i].Local = name })
			}
		}
	case *ast.IfStmt:
		r.expr(n.Test, s)
		r.block(n.Consequent, s)
		r.block(n.Alternate, s)
	case *ast.BlockStmt:
		r.block(n.Body, s)
	case *ast.ForStmt:
		head := newScope(s)
		r.stmt(n.Init, head)
		r.expr(n.Test, head)
		r.expr(n.Update, head)
		r.block(n.Body, head)
	case *ast.ForInStmt:
		head := newScope(s)
		if n.Keyword != "" {
			r.pattern(n.Left, head, n.Keyword == "var")
		} else {
			r.expr(n.Left, head)
		}
		r.expr(n.Right, head)
		r.block(n.Body, head)
	case *ast.WhileStmt:
		r.expr(n.Test, s)
		r.block(n.Body, s)
	case *ast.DoWhileStmt:
		r.block(n.Body, s)
		r.expr(n.Test, s)
	case *ast.SwitchStmt:
		r.expr(n.Discriminant, s)
		body := newScope(s)
		for _, c := range n.Cases {
			r.expr(c.Test, body)
			r.stmts(c.Body, body)
		}
	case *ast.TryStmt:
		r.block(n.Body, s)
		if c := n.Catch; c != nil {
			binding := newScope(s)
			if c.ParamTarget != nil {
				r.pattern(c.ParamTarget, binding, false)
				r.text(&c.Param)
			} else {
				r.declare(binding, c.Param, false, func(name string) { c.Param = name })
			}
			r.block(c.Body, binding)
		}
		r.block(n.Finally, s)
	case *ast.LabeledStmt:
		r.stmt(n.Body, s)
	default:
		r.p.bail(st.Pos(), fmt.Sprintf("renaming in a %T", st))
	}
}

func (r *renamer) exprs(list []ast.Expr, s *bindScope) {
	for _, e := range list {
		r.expr(e, s)
	}
}

func (r *renamer) expr(e ast.Expr, s *bindScope) {
	switch n := e.(type) {
	case *ast.ThisExpr:
		if r.module && r.receivers == 0 {
			// esbuild writes it as `void 0`.
			r.p.bail(n.Position, "`this` at the top level of a module")
		}
	case nil, *ast.Literal, *ast.ImportMetaExpr, *ast.MetaProperty:
	case *ast.Identifier:
		r.identifier(s, n)
	case *ast.CallExpr:
		if id, ok := n.Callee.(*ast.Identifier); ok && id.Name == "eval" {
			r.p.bail(n.Position, "a direct `eval`")
		}
		r.expr(n.Callee, s)
		r.exprs(n.Args, s)
	case *ast.MemberExpr:
		r.expr(n.Object, s)
		if n.Computed {
			r.expr(n.Property, s)
		}
	case *ast.BinaryExpr:
		// Long operator chains lean to the left.
		var rights []ast.Expr
		var left ast.Expr = n
		for {
			b, ok := left.(*ast.BinaryExpr)
			if !ok {
				break
			}
			rights = append(rights, b.Right)
			left = b.Left
		}
		r.expr(left, s)
		for i := len(rights) - 1; i >= 0; i-- {
			r.expr(rights[i], s)
		}
	case *ast.UnaryExpr:
		r.expr(n.Arg, s)
	case *ast.AwaitExpr:
		r.expr(n.Arg, s)
	case *ast.ConditionalExpr:
		r.expr(n.Test, s)
		r.expr(n.Consequent, s)
		r.expr(n.Alternate, s)
	case *ast.TypeAssertion:
		r.expr(n.Expr, s)
	case *ast.ParenExpr:
		r.expr(n.Expr, s)
	case *ast.NewExpr:
		r.expr(n.Callee, s)
		r.exprs(n.Args, s)
	case *ast.ArrowFn:
		if n.Function {
			r.receivers++
			defer func() { r.receivers-- }()
		}
		r.function(n, n.Params, n.Body, s)
	case *ast.ClassExpr:
		if n.Class.Name != "" {
			s = newScope(s)
			r.declare(s, n.Class.Name, false, func(name string) { n.Class.Name = name })
		}
		r.class(n.Class, s)
	case *ast.ObjectExpr:
		for _, prop := range n.Properties {
			r.expr(prop.KeyExpr, s)
			r.expr(prop.Value, s)
			r.unshorthand(prop)
		}
	case *ast.ArrayExpr:
		r.exprs(n.Elements, s)
	case *ast.TemplateExpr:
		r.exprs(n.Parts, s)
	case *ast.TaggedTemplateExpr:
		r.expr(n.Tag, s)
		r.exprs(n.Quasi.Parts, s)
	case *ast.DynamicImport:
		r.expr(n.Arg, s)
		r.expr(n.Options, s)
	case *ast.JSXElement:
		r.tag(n, s)
		for _, a := range n.Opening.Attributes {
			r.expr(a.Value, s)
		}
		r.children(n.Children, s)
	case *ast.JSXFragment:
		r.expr(n.Key, s)
		r.children(n.Children, s)
	default:
		r.p.bail(e.Pos(), fmt.Sprintf("renaming in a %T", e))
	}
}

func (r *renamer) children(list []ast.JSXChild, s *bindScope) {
	for _, c := range list {
		switch n := c.(type) {
		case *ast.JSXExprContainer:
			r.expr(n.Expression, s)
		case *ast.JSXElementChild:
			r.expr(n.Element, s)
		case *ast.JSXFragmentChild:
			r.expr(n.Fragment, s)
		}
	}
}

// tag records the binding a component tag reads: `<Item>` or `<ns.item>`,
// but not an HTML or custom element.
func (r *renamer) tag(el *ast.JSXElement, s *bindScope) {
	name := el.Opening.Name
	root, member, dotted := strings.Cut(name, ".")
	if strings.ContainsAny(root, "-:") {
		return
	}
	first, _ := utf8.DecodeRuneInString(root)
	if !dotted && unicode.IsLower(first) {
		return
	}
	r.ref(s, root, func(renamed string) {
		if dotted {
			renamed += "." + member
		}
		el.Opening.Name = renamed
		if el.Closing != nil {
			el.Closing.Name = renamed
		}
	})
}
