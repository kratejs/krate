package irtree

import (
	"hash/fnv"
	"reflect"
	"sort"
	"strconv"
	"strings"

	"github.com/kratejs/krate/packages/compiler/ast"
	"github.com/kratejs/krate/packages/compiler/internal/diag"
	"github.com/kratejs/krate/packages/compiler/internal/escape"
	"github.com/kratejs/krate/packages/compiler/internal/jsvalue"
)

// SSR expression helpers

// collectModuleConsts scans the module-level (top-of-file) variable
// declarations and constant-folds those with statically-evaluable initializers
// into a name -> value map (legacy string form, for the build's cross-module
// merge). Later declarations may reference earlier ones (const c = a + b).
func collectModuleConsts(prog *ast.Program) map[string]string {
	out := make(map[string]string)
	for name, v := range typedModuleConsts(collectModuleConstInits(prog), nil, nil) {
		if s := legacyConstString(nil, v); s != "" {
			out[name] = s
		}
	}
	return out
}

// collectModuleConstInits returns the initializer expression for every
// module-level `const X = <expr>`/`let`/`var` binding. Unlike collectModuleConsts
// (which folds to a bare value string), this preserves the AST so a module const
// referenced by client code can be rendered as valid JS with generateExprJS
// (keeping strings quoted and arrays/objects as real literals).
func collectModuleConstInits(prog *ast.Program) map[string]ast.Expr {
	out := make(map[string]ast.Expr)
	if prog == nil {
		return out
	}
	for _, stmt := range prog.Body {
		var vs *ast.VarStmt
		var cls *ast.ClassDecl
		switch s := stmt.(type) {
		case *ast.VarStmt:
			vs = s
		case *ast.ClassDecl:
			cls = s
		case *ast.ExportStmt:
			switch d := s.Declaration.(type) {
			case *ast.VarStmt:
				vs = d
			case *ast.ClassDecl:
				cls = d
			}
		}
		if cls != nil && cls.Name != "" && !isComponentClass(cls) {
			// A plain class is a module value like any other binding.
			out[cls.Name] = &ast.ClassExpr{Position: cls.Position, Class: cls}
		}
		if vs == nil {
			continue
		}
		for _, decl := range vs.Decls {
			if decl.Name != "" && decl.Init != nil {
				out[decl.Name] = decl.Init
				continue
			}
			addDestructuredModuleConst(out, decl)
		}
	}
	return out
}

// isComponentClass reports a class that extends a React component base; those
// are lowered to function components, not emitted as values.
func isComponentClass(c *ast.ClassDecl) bool {
	switch sc := c.SuperClass.(type) {
	case *ast.Identifier:
		return sc.Name == "Component" || sc.Name == "PureComponent"
	case *ast.MemberExpr:
		if p, ok := sc.Property.(*ast.Identifier); ok {
			return p.Name == "Component" || p.Name == "PureComponent"
		}
	}
	return false
}

// addDestructuredModuleConst records the bindings of a module-level
// destructuring (`const { api, useStore } = create(...)`). The initializer
// runs once under a synthetic name and each binding reads its member, so a
// store factory is not instantiated per binding.
func addDestructuredModuleConst(out map[string]ast.Expr, decl *ast.VarDecl) {
	if decl == nil || !decl.IsDestructuring || decl.Init == nil || decl.Target == nil {
		return
	}
	type member struct {
		name string
		key  ast.Expr
	}
	var members []member
	switch t := decl.Target.(type) {
	case *ast.ObjectExpr:
		for _, p := range t.Properties {
			if p == nil || p.Spread || p.Computed || p.Method || p.Key == "" {
				return
			}
			name, isID := p.Value.(*ast.Identifier)
			if !isID {
				return
			}
			members = append(members, member{name: name.Name, key: &ast.Literal{Kind: ast.StringLit, Value: p.Key}})
		}
	case *ast.ArrayExpr:
		for i, el := range t.Elements {
			if el == nil {
				continue
			}
			name, isID := el.(*ast.Identifier)
			if !isID {
				return
			}
			members = append(members, member{name: name.Name, key: &ast.Literal{Kind: ast.NumberLit, Value: strconv.Itoa(i)}})
		}
	default:
		return
	}
	if len(members) == 0 {
		return
	}
	h := fnv.New32a()
	_, _ = h.Write([]byte(GenerateExprJS(decl.Init, nil)))
	tmp := "__kmod_" + strconv.FormatUint(uint64(h.Sum32()), 16)
	out[tmp] = decl.Init
	for _, m := range members {
		out[m.name] = &ast.MemberExpr{Object: &ast.Identifier{Name: tmp}, Property: m.key, Computed: true}
	}
}

// evalValue folds expr against the current component scope (signals, props,
// locals, module constants) with cva factories and server-action URLs.
func (b *builder) evalValue(expr ast.Expr) jsvalue.Value {
	if expr == nil {
		return jsvalue.Undefined()
	}
	v := b.constInterp(b.localProps).Eval(expr)
	if !v.ContainsUnknown() {
		return v
	}
	if fallback, ok := b.evalPureWithJS(expr); ok {
		return fallback
	}
	return v
}

// bakesOnly reports whether the component being built ships no code to the
// browser (a server or static component): everything it computes is final at
// build time, so the build clock and the random number generator are fair game
// for every value, locals included.
func (b *builder) bakesOnly() bool {
	return b.currentNode != nil && (b.currentNode.Tier == TierServer || b.currentNode.Tier == TierStatic)
}

// evalValueVolatile is evalValue for text that is baked into the HTML: it may
// read the build clock (`new Date()`, `Date.now()`) and `Math.random()`. A
// value computed this way is wrong as a constant in hydration code, where the
// expression runs again, so only slot initials and static attribute values
// use it.
func (b *builder) evalValueVolatile(expr ast.Expr) jsvalue.Value {
	if expr == nil {
		return jsvalue.Undefined()
	}
	in := b.constInterp(b.localProps)
	in.Volatile = true
	v := in.Eval(expr)
	if !v.ContainsUnknown() {
		return v
	}
	return b.evalValue(expr)
}

// constInterp returns a const-folding interpreter over props that also knows
// the builder's cva factories and server-action URLs.
func (b *builder) constInterp(props valueMap) *jsvalue.Interp {
	if b.signalMemo == nil {
		b.signalMemo = make(signalMemo)
	}
	in := newConstInterpMemo(b.sigMap(), props, b.signalMemo)
	in.Volatile = b.bakesOnly()
	ident, call := in.Hooks.Ident, in.Hooks.Call
	callables := map[string]jsvalue.Value{}
	in.Hooks.Ident = func(name string) (jsvalue.Value, bool) {
		if u, ok := b.actionURLs[name]; ok {
			if _, shadowed := props[name]; !shadowed {
				return jsvalue.String(u), true
			}
		}
		if v, ok := ident(name); ok {
			return v, true
		}
		if _, shadowed := props[name]; !shadowed {
			if v, ok := b.moduleCallable(in, name, callables); ok {
				return v, true
			}
			// A module constant the build could not compute reports why,
			// rather than reading as an unresolved name.
			if why, ok := b.moduleConstWhy[name]; ok {
				if _, local := in.Scope.Lookup(name); !local {
					return jsvalue.Dynamic(ModuleConstUnknownPrefix + name + " is not known at build time: " + why), true
				}
			}
		}
		return jsvalue.Value{}, false
	}
	member := in.Hooks.Member
	in.Hooks.Member = func(m *ast.MemberExpr) (jsvalue.Value, bool) {
		// props.X reads what the call site passed, never a local or module
		// constant that happens to share the name.
		if b.propKeys != nil && sameValueMap(props, b.localProps) {
			if id, ok := m.Object.(*ast.Identifier); ok && id.Name == "props" {
				if name, ok := staticMemberName(m); ok && !b.propKeys[name] && name != "children" && !strings.HasPrefix(name, "__krate") && !b.localFuncProps[name] {
					if _, shadowed := in.Scope.Lookup(id.Name); !shadowed {
						if obj, isObj := props["props"]; !isObj || !obj.IsObject() {
							return jsvalue.Undefined(), true
						}
					}
				}
			}
		}
		// A function prop passed by the caller has no const value; reading it
		// as props.X must not look like an omitted prop (undefined), or a
		// destructuring default would replace it.
		if len(b.localFuncProps) > 0 && !m.Computed {
			if id, ok := m.Object.(*ast.Identifier); ok && id.Name == "props" {
				if p, ok := m.Property.(*ast.Identifier); ok && b.localFuncProps[p.Name] {
					if _, known := props[p.Name]; !known {
						if _, shadowed := in.Scope.Lookup(id.Name); !shadowed {
							return jsvalue.Dynamic("function prop " + p.Name), true
						}
					}
				}
			}
		}
		return member(m)
	}
	in.Hooks.Call = func(c *ast.CallExpr) (jsvalue.Value, bool) {
		if id, ok := c.Callee.(*ast.Identifier); ok {
			if id.Name == "untrack" && b.programBinds(id.Name) {
				// The program's own untrack runs as written.
				return jsvalue.Value{}, false
			}
			if spec, ok := b.cvaFactories[id.Name]; ok {
				return foldCVAValue(in, spec, c.Args), true
			}
			if id.Name == "twMerge" {
				if _, isProp := props[id.Name]; !isProp {
					return foldClassValues(in, c.Args, true), true
				}
			}
		}
		return call(c)
	}
	return in
}

// programBinds reports whether name is a function or constant of the
// program, or an import from a module other than @krate/runtime, so a call
// of it is not the runtime helper of that name.
func (b *builder) programBinds(name string) bool {
	if b.functions[name] != nil {
		return true
	}
	if _, ok := b.moduleConstInits[name]; ok {
		return true
	}
	if imp, ok := b.externalImports[name]; ok && strings.Trim(imp.Source, "\"'") != "@krate/runtime" {
		return true
	}
	return false
}

// foldCVAValue folds a cva factory call against a statically-known selection.
func foldCVAValue(in *jsvalue.Interp, spec *CVASpec, args []ast.Expr) jsvalue.Value {
	if len(args) == 0 {
		return jsvalue.String(spec.Fold(nil, ""))
	}
	obj := in.Eval(args[0])
	if obj.IsUnknown() {
		return obj
	}
	return spec.FoldValue(obj)
}

// evalAttrConst resolves a JSX attribute value at build time, folding class
// helpers (cn/clsx/twMerge), cva variant calls and server-action URLs in
// addition to ordinary constants.
func (b *builder) evalAttrConst(expr ast.Expr) jsvalue.Value {
	if expr == nil {
		return jsvalue.Undefined()
	}
	if mem, ok := expr.(*ast.MemberExpr); ok && !mem.Computed {
		if obj, ok := mem.Object.(*ast.Identifier); ok && obj.Name == "props" {
			if prop, ok := mem.Property.(*ast.Identifier); ok {
				if raw, ok := b.localProps[prop.Name]; ok && raw.Kind() == jsvalue.KindString {
					if u := strings.Trim(raw.StringValue(), `"'`); strings.Contains(u, "/__krate/action/") {
						return jsvalue.String(u)
					}
				}
			}
		}
	}
	return b.evalValue(expr)
}

// evalAttrInitial is evalAttrConst for the value written into the HTML, which
// may read the build clock (see evalValueVolatile). Folding a local from an
// attribute value keeps using evalAttrConst.
func (b *builder) evalAttrInitial(expr ast.Expr) jsvalue.Value {
	if expr != nil {
		if v := b.evalAttrConst(expr); !v.ContainsUnknown() {
			return v
		}
	}
	return b.evalValueVolatile(expr)
}

// evalAttrInitialString is evalAttrInitial in the legacy string form.
func (b *builder) evalAttrInitialString(expr ast.Expr) string {
	return legacyConstString(expr, b.evalAttrInitial(expr))
}

// evalAttrValue is evalAttrConst in the legacy string form expected by the
// attribute serialization and binding initials, so className folds
// consistently across render paths.
func (b *builder) evalAttrValue(expr ast.Expr) string {
	return legacyConstString(expr, b.evalAttrConst(expr))
}

// evalConstWithSignals evaluates a constant expression, resolving signal reads
// (name()) and bare signal identifiers to their initial values, and returns it
// in the legacy string form. Used to compute SSR initial values of dynamic
// attributes like data-state={open() ? "open" : "closed"}. props maps component
// parameter names (and folded locals) to their build-time values.
func evalConstWithSignals(expr ast.Expr, signals map[string]ast.Expr, props valueMap) string {
	if expr == nil {
		return ""
	}
	return legacyConstString(expr, evalConstValue(expr, signals, props))
}

// operandLeaks reports whether expr depends on a value that is not known at
// build time (an unresolved identifier, an unsupported construct, ...).
func operandLeaks(expr ast.Expr, signals map[string]ast.Expr, props valueMap) bool {
	if expr == nil {
		return false
	}
	return evalConstValue(expr, signals, props).ContainsUnknown()
}

// updateTextSlotInitials walks slot children and updates TextSlot.Initial
// values from the resolved signal declarations.
func updateTextSlotInitials(children []SlotNode, signals []SignalDecl) {
	signalMap := make(map[string]string)
	for _, sig := range signals {
		if sig.Initial != "" {
			initial := sig.Initial
			if !sig.IsString {
				// Non-string initials (booleans, null) render with React child
				// semantics: `{flag()}` with flag=false shows nothing.
				if t, ok := childText(jsvalue.FromLegacy(initial)); ok {
					initial = t
				}
			}
			signalMap[sig.Name] = initial
		}
	}
	for _, child := range children {
		switch c := child.(type) {
		case *TextSlot:
			if initial, ok := signalMap[c.Signal.Name]; ok {
				c.Initial = initial
			}
		case *ComponentSlot:
			if c.Component != nil {
				updateTextSlotInitials(c.Component.Children, signals)
			}
		}
	}
}

// SSR-evaluated child components

// extractPropsAST extracts raw AST expressions from JSX attributes.
func extractPropsAST(el *ast.JSXElement) map[string]ast.Expr {
	props := make(map[string]ast.Expr)
	for _, attr := range el.Opening.Attributes {
		if attr.Spread || isShowIfAttr(attr.Name) || isReactDirectiveAttr(attr.Name) {
			continue
		}
		// A bare attribute (`<Child disabled />`) means boolean true; keep it so
		// rest props and `{...props}` forwarding preserve it.
		if attr.Value == nil {
			props[attr.Name] = &ast.Literal{Kind: ast.BoolLit, Value: "true"}
			continue
		}
		props[attr.Name] = attr.Value
	}
	return props
}

// expandSpreadAttrs replaces `{...name}` spreads that resolve to a known rest
// or props parameter with the call-site attributes it collected, in React's
// order (a later attribute or spread overrides an earlier one). Spreads that
// cannot be resolved are left untouched (and later skipped). The second
// return value reports whether such a spread was expanded, so the caller can
// flow call-site children through it (React includes `children` in the props
// object, so `<Comp {...props}/>` forwards them).
func (b *builder) expandSpreadAttrs(attrs []*ast.JSXAttr) ([]*ast.JSXAttr, bool) {
	return b.mergeRestSpreads(attrs, false)
}

// expandForwardedSpreadAttrs is expandSpreadAttrs for an element built in the
// component that owns the rest parameter. The call-site expressions belong to
// the parent's scope, so a forwarded value that is not a literal is read
// through the component's own props object (`props.title`): SSR resolves it
// from the call-site values and hydration reads the props registry, instead of
// referencing parent bindings that are not in this component's scope.
func (b *builder) expandForwardedSpreadAttrs(attrs []*ast.JSXAttr) ([]*ast.JSXAttr, bool) {
	return b.mergeRestSpreads(attrs, true)
}

func (b *builder) mergeRestSpreads(attrs []*ast.JSXAttr, viaProps bool) ([]*ast.JSXAttr, bool) {
	return MergeSpreadAttrs(attrs, func(attr *ast.JSXAttr) SpreadExpansion {
		rest := b.restAttrs(attr.Value)
		if rest == nil {
			return b.constObjectSpread(attr)
		}
		exp := SpreadExpansion{Resolved: true, ForwardsChildren: true}
		for _, name := range sortedKeysExpr(rest) {
			value := rest[name]
			if viaProps {
				value = forwardedPropExpr(name, value)
			}
			exp.Attrs = append(exp.Attrs, &ast.JSXAttr{Position: attr.Position, Name: name, Value: value})
		}
		return exp
	})
}

// constObjectSpread expands a spread whose value folds to a known object at
// build time into one attribute per own key, each reading `expr[key]`. A
// nullish value contributes nothing; a key whose value is not known at build
// time becomes a hydration binding. Scope-helper spreads and values with no
// build-time value stay unresolved.
func (b *builder) constObjectSpread(attr *ast.JSXAttr) SpreadExpansion {
	// A spread that reads state is applied by the runtime (SpreadAttr) so it
	// re-applies when the state changes.
	if b.referencesSignal(attr.Value) {
		return SpreadExpansion{}
	}
	return b.constObjectSpreadInitial(attr)
}

// constObjectSpreadInitial expands a spread by its build-time (initial) value,
// for the markup rendered before hydration.
func (b *builder) constObjectSpreadInitial(attr *ast.JSXAttr) SpreadExpansion {
	if isScopeHelperExpr(attr.Value) {
		return SpreadExpansion{}
	}
	v := b.evalAttrConst(attr.Value)
	if v.IsNullish() {
		return SpreadExpansion{Resolved: true}
	}
	if !v.IsObject() {
		return SpreadExpansion{}
	}
	exp := SpreadExpansion{Resolved: true}
	for _, k := range v.Keys() {
		if k == "children" {
			exp.ForwardsChildren = true
			continue
		}
		exp.Attrs = append(exp.Attrs, &ast.JSXAttr{Position: attr.Position, Name: k, Value: &ast.MemberExpr{
			Position: attr.Position,
			Object:   attr.Value,
			Property: &ast.Literal{Position: attr.Position, Kind: ast.StringLit, Value: k},
			Computed: true,
		}})
	}
	return exp
}

// forwardedPropExpr returns the expression a component uses to read a
// call-site prop it forwards: the literal itself, or `props.<name>`.
func forwardedPropExpr(name string, callSite ast.Expr) ast.Expr {
	if _, isLit := callSite.(*ast.Literal); isLit {
		return callSite
	}
	pos := callSite.Pos()
	if isJSIdentifier(name) {
		return &ast.MemberExpr{Position: pos, Object: &ast.Identifier{Position: pos, Name: "props"}, Property: &ast.Identifier{Position: pos, Name: name}}
	}
	return &ast.MemberExpr{Position: pos, Object: &ast.Identifier{Position: pos, Name: "props"}, Property: &ast.Literal{Position: pos, Kind: ast.StringLit, Value: name}, Computed: true}
}

// restAttrs resolves a spread value expression to the attribute map of a known
// rest parameter, or nil.
func (b *builder) restAttrs(expr ast.Expr) map[string]ast.Expr {
	if b.restProps == nil {
		return nil
	}
	switch e := expr.(type) {
	case *ast.Identifier:
		return b.restProps[e.Name]
	case *ast.MemberExpr:
		// `{...props.rest}` style is not tracked; only top-level rest names.
		return nil
	}
	return nil
}

// sortedKeysExpr returns map keys in sorted order for deterministic output.
func sortedKeysExpr(m map[string]ast.Expr) []string {
	keys := make([]string, 0, len(m))
	for k := range m {
		keys = append(keys, k)
	}
	sort.Strings(keys)
	return keys
}

// resolveTagAlias resolves a JSX tag name that is bound to a variable to the
// concrete tag it names, when the binding folds at build time:
//
//	const Comp = asChild ? Slot : "button";  <Comp/>
//	const Tag = "section";                  <Tag/>   (also a prop or its default)
//
// Returns "" when the name is not such an alias or the value depends on a
// runtime signal or an unknown input (the caller then reports it).
func (b *builder) resolveTagAlias(name string) string {
	// Only uppercase tags are component references; lowercase tags are always
	// intrinsic HTML elements and must never alias a same-named local.
	if len(name) == 0 || name[0] < 'A' || name[0] > 'Z' {
		return ""
	}
	for _, stmt := range b.localFnBody {
		vs, ok := stmt.(*ast.VarStmt)
		if !ok {
			continue
		}
		for _, decl := range vs.Decls {
			if decl.Name != name || decl.Init == nil {
				continue
			}
			if b.referencesSignal(decl.Init) {
				// Folded locals keep their build-time initial; a tag read
				// from a signal must not freeze at it.
				return ""
			}
			if tag := b.foldTagExpr(decl.Init); tag != "" {
				return tag
			}
		}
	}
	return b.tagFromScope(name)
}

// tagFromScope returns the HTML tag a variable holds when the build knows its
// value: a module constant, a prop passed by the caller, a parameter default
// or a local that folded.
func (b *builder) tagFromScope(name string) string {
	if b.isSignalName(name) {
		return ""
	}
	if v, ok := b.localProps[name]; ok && v.Kind() == jsvalue.KindString {
		if tag := v.StringValue(); IsHTMLTagName(tag) {
			return tag
		}
	}
	return ""
}

// IsHTMLTagName reports whether s can name an intrinsic element: it starts
// with a lowercase letter, so it is never mistaken for a component.
func IsHTMLTagName(s string) bool {
	if s == "" || s[0] < 'a' || s[0] > 'z' {
		return false
	}
	for i := 1; i < len(s); i++ {
		c := s[i]
		if !(c >= 'a' && c <= 'z' || c >= 'A' && c <= 'Z' || c >= '0' && c <= '9' || c == '-') {
			return false
		}
	}
	return true
}

// SlotMemberTag returns "Slot" for `Slot.Root` or `Slot.Slot`, the umbrella
// radix-ui spelling of the asChild primitive (the compiler binds it to Krate's
// Slot, see bundler.rewriteRadixSlotImport), and "" for any other member.
func SlotMemberTag(e *ast.MemberExpr) string {
	obj, ok1 := e.Object.(*ast.Identifier)
	prop, ok2 := e.Property.(*ast.Identifier)
	if ok1 && ok2 && !e.Computed && obj.Name == "Slot" && (prop.Name == "Root" || prop.Name == "Slot") {
		return "Slot"
	}
	return ""
}

// foldTagExpr resolves a tag expression to a concrete tag name when it is a
// literal tag string, a conditional whose test folds, or any expression whose
// value folds to a tag string. Slot/forwardRef-style wrappers fold to
// themselves. Returns "" when unresolvable.
func (b *builder) foldTagExpr(expr ast.Expr) string {
	// A tag that reads a signal changes after hydration; the build-time
	// initial would freeze the element, so it does not fold.
	if _, lit := expr.(*ast.Literal); !lit && b.referencesSignal(expr) {
		return ""
	}
	switch e := expr.(type) {
	case *ast.Literal:
		if e.Kind == ast.StringLit {
			return e.Value
		}
		return ""
	case *ast.Identifier:
		if tag := b.tagFromScope(e.Name); tag != "" {
			return tag
		}
		// A component reference (Slot, Button, ...) is already a valid tag.
		if e.Name != "" && e.Name[0] >= 'A' && e.Name[0] <= 'Z' {
			return e.Name
		}
		return ""
	case *ast.ConditionalExpr:
		testV := b.evalValue(e.Test)
		if testV.IsUnknown() {
			return ""
		}
		if testV.ToBoolean() {
			return b.foldTagExpr(e.Consequent)
		}
		return b.foldTagExpr(e.Alternate)
	case *ast.MemberExpr:
		if tag := SlotMemberTag(e); tag != "" {
			return tag
		}
	case *ast.TypeAssertion:
		return b.foldTagExpr(e.Expr)
	case *ast.ParenExpr:
		return b.foldTagExpr(e.Expr)
	}
	if v := b.evalValue(expr); !v.ContainsUnknown() && v.Kind() == jsvalue.KindString && IsHTMLTagName(v.StringValue()) {
		return v.StringValue()
	}
	return ""
}

// paramDefaultValue returns the build-time value for an omitted parameter: its
// default expression when the pattern declares one (`asChild = false`), else
// "undefined".
func (b *builder) paramDefaultValue(fn *ast.FnDecl, name string) jsvalue.Value {
	for _, p := range fn.Params {
		if p == nil || p.Name == "" {
			continue
		}
		if p.Name == name && p.Default != nil {
			return b.evalValue(p.Default)
		}
		// Destructured member with a default: `{ asChild = false }`.
		if p.Name == "{...}" {
			if def := destructuredParamDefault(p.Pattern, name); def != nil {
				return b.evalValue(def)
			}
		}
	}
	return jsvalue.Undefined()
}

// destructuredParamDefault returns the default expression for a binding in a
// destructuring pattern (`{ asChild = false }`), or nil.
func destructuredParamDefault(pattern, name string) ast.Expr {
	p := pattern
	if len(p) >= 2 && p[0] == '{' && p[len(p)-1] == '}' {
		p = p[1 : len(p)-1]
	}
	for _, part := range splitTopLevel(p) {
		part = strings.TrimSpace(part)
		if part == "" {
			continue
		}
		// `key: value = default` or `name = default`.
		if colon := indexTopLevel(part, ":"); colon >= 0 {
			value := strings.TrimSpace(part[colon+1:])
			if eq := strings.Index(value, "="); eq >= 0 {
				bound := strings.TrimSpace(value[:eq])
				if bound == name {
					return parseExprFragment(strings.TrimSpace(value[eq+1:]))
				}
			}
			continue
		}
		if eq := strings.Index(part, "="); eq >= 0 {
			bound := strings.TrimSpace(part[:eq])
			if bound == name {
				return parseExprFragment(strings.TrimSpace(part[eq+1:]))
			}
		}
	}
	return nil
}

// parseExprFragment parses a small expression source fragment back to an AST.
func parseExprFragment(src string) ast.Expr {
	if src == "" {
		return nil
	}
	prog := parseExprAsProgram(src)
	if prog == nil {
		return nil
	}
	for _, stmt := range prog.Body {
		if es, ok := stmt.(*ast.ExprStmt); ok {
			return es.Expression
		}
	}
	return nil
}

// restProps builds the attrs a component's rest parameter collects (those not
// bound by a named/destructured parameter), or nil when it has no rest param.
func restProps(fn *ast.FnDecl, attrs map[string]ast.Expr) map[string]ast.Expr {
	if fnRestParamName(fn) == "" {
		return nil
	}
	bound := boundParamSet(fn)
	rest := make(map[string]ast.Expr)
	for name, expr := range attrs {
		// Context values the compiler passes along with the props are not
		// props of the component, so they never reach its rest object.
		if !bound[name] && !strings.HasPrefix(name, contextPropPrefix) {
			rest[name] = expr
		}
	}
	return rest
}

// boundParamSet lists the call-site prop names a function binds itself: its
// parameter names plus the keys a normalized rest parameter excludes (see
// normalizePropsFn).
func boundParamSet(fn *ast.FnDecl) map[string]bool {
	bound := make(map[string]bool)
	for _, n := range extractParamNames(fn) {
		bound[n] = true
	}
	for _, p := range fn.Params {
		if p != nil && p.IsRest && p.Pattern != "" {
			for _, n := range destructuredParamNames(p.Pattern) {
				bound[n] = true
			}
		}
	}
	return bound
}

// restPropsFor builds the rest-parameter map (name -> collected attrs) for a
// component given its call-site attrs, or nil when it has no rest parameter.
func (b *builder) restPropsFor(restName string, fn *ast.FnDecl, attrs map[string]ast.Expr) map[string]map[string]ast.Expr {
	if restName == "" {
		return nil
	}
	rest := restProps(fn, attrs)
	if rest == nil {
		rest = map[string]ast.Expr{}
	}
	return map[string]map[string]ast.Expr{restName: rest}
}

// propBindingsToLocalProps builds the child component's local-prop scope from
// its call-site attrs: whole-props components (`function C(props)`, including
// components normalized from destructuring) receive every call-site attribute
// under its key, and destructured parameters resolve each bound name with its
// default or nested pattern value. Constant context markers from parent are
// preserved. Used when walking a signal-less component's own return JSX so
// props, className={cn(...)} etc. fold correctly.
func (b *builder) propBindingsToLocalProps(fn *ast.FnDecl, attrs map[string]ast.Expr, parent valueMap) valueMap {
	out := make(valueMap, len(attrs))
	for k, v := range parent {
		if strings.HasPrefix(k, contextMarkerPrefix) {
			out[k] = v
		}
	}
	paramNames := extractParamNames(fn)
	if len(paramNames) == 1 && paramNames[0] == "props" {
		for name, expr := range attrs {
			out[name] = b.resolveBindingValue(expr, parent)
		}
		return out
	}
	for _, name := range paramNames {
		if expr, ok := attrs[name]; ok {
			out[name] = b.resolveBindingValue(expr, parent)
		} else if fn != nil {
			out[name] = b.paramDefaultValue(fn, name)
		} else {
			out[name] = jsvalue.Undefined()
		}
	}
	propsObj := jsvalue.NewObject()
	for name, expr := range attrs {
		propsObj.Set(name, b.resolveBindingValue(expr, parent))
	}
	for name, v := range b.nestedPatternValues(fn, propsObj) {
		out[name] = v
	}
	return out
}

// extractParamNames returns the parameter names of a function declaration. For
// destructured object/array patterns (param.Name is "{...}"/"[...]") it returns
// the bound names contained in the pattern so call-site attributes can be
// matched to the locals they bind.
func extractParamNames(fn *ast.FnDecl) []string {
	var names []string
	for _, p := range fn.Params {
		// A normalized rest parameter (see normalizePropsFn) is not a prop.
		if p.IsRest && p.Pattern != "" {
			continue
		}
		switch p.Name {
		case "{...}":
			names = append(names, destructuredParamNames(p.Pattern)...)
		case "[...]":
			names = append(names, destructuredParamNames(p.Pattern)...)
		default:
			if p.Name != "" {
				names = append(names, p.Name)
			}
		}
	}
	return names
}

// destructuredRestName returns the trailing rest binding name of an object
// pattern (e.g. `props` in `{ a, ...props }`), or "" when there is none.
func destructuredRestName(pattern string) string {
	p := pattern
	if len(p) >= 2 && ((p[0] == '{' && p[len(p)-1] == '}') || (p[0] == '[' && p[len(p)-1] == ']')) {
		p = p[1 : len(p)-1]
	}
	for _, part := range splitTopLevel(p) {
		part = strings.TrimSpace(part)
		if strings.HasPrefix(part, "...") {
			name := strings.TrimSpace(part[3:])
			if eq := strings.Index(name, "="); eq >= 0 {
				name = strings.TrimSpace(name[:eq])
			}
			return name
		}
	}
	return ""
}

// fnRestParamName returns the rest-parameter name of a component function
// (destructured `{...props}` or a bare `...props`), or "".
func fnRestParamName(fn *ast.FnDecl) string {
	if fn == nil {
		return ""
	}
	for _, p := range fn.Params {
		if p.IsRest && p.Name != "" {
			return p.Name
		}
		if p.Name == "{...}" {
			if name := destructuredRestName(p.Pattern); name != "" {
				return name
			}
		}
	}
	return ""
}

// plainPropsParamName returns the name of a component's whole-props
// parameter (`props` in `function Btn(props)`), or "" when the first
// parameter is destructured or absent.
func plainPropsParamName(fn *ast.FnDecl) string {
	if fn == nil || len(fn.Params) == 0 {
		return ""
	}
	p := fn.Params[0]
	if p.IsRest || p.Pattern != "" || p.Name == "" || p.Name == "{...}" || p.Name == "[...]" {
		return ""
	}
	return p.Name
}

// callSiteAttrs returns the call-site attributes a props object carries,
// without the compiler's synthetic context props.
func callSiteAttrs(attrs map[string]ast.Expr) map[string]ast.Expr {
	out := make(map[string]ast.Expr, len(attrs))
	for name, expr := range attrs {
		if strings.HasPrefix(name, contextPropPrefix) {
			continue
		}
		out[name] = expr
	}
	return out
}

// destructuredParamNames extracts the binding identifiers from a destructuring
// pattern source string (e.g. "{ className, size, ...rest }" -> [className,
// size, rest]). Keys with a rename (`{ a: b }`) bind `b`. It is a lightweight
// scan over the pattern text produced by the parser.
func destructuredParamNames(pattern string) []string {
	var names []string
	p := pattern
	// Strip outer braces/brackets.
	if len(p) >= 2 && ((p[0] == '{' && p[len(p)-1] == '}') || (p[0] == '[' && p[len(p)-1] == ']')) {
		p = p[1 : len(p)-1]
	}
	for _, part := range splitTopLevel(p) {
		part = strings.TrimSpace(part)
		if part == "" {
			continue
		}
		if strings.HasPrefix(part, "...") {
			part = strings.TrimSpace(part[3:])
		}
		// `key: value` (rename) binds value; nested patterns recurse.
		if colon := indexTopLevel(part, ":"); colon >= 0 {
			value := strings.TrimSpace(part[colon+1:])
			if strings.HasPrefix(value, "{") || strings.HasPrefix(value, "[") {
				names = append(names, destructuredParamNames(patternOnly(value))...)
			} else if eq := strings.Index(value, "="); eq >= 0 {
				names = append(names, strings.TrimSpace(value[:eq]))
			} else {
				names = append(names, value)
			}
			continue
		}
		// Nested pattern without rename.
		if strings.HasPrefix(part, "{") || strings.HasPrefix(part, "[") {
			names = append(names, destructuredParamNames(patternOnly(part))...)
			continue
		}
		// Default value (`x = 1`).
		if eq := strings.Index(part, "="); eq >= 0 {
			part = strings.TrimSpace(part[:eq])
		}
		if part != "" {
			names = append(names, part)
		}
	}
	return names
}

// splitTopLevel splits a pattern body on commas that are not nested inside
// braces, brackets, or parentheses.
func splitTopLevel(s string) []string {
	var parts []string
	depth := 0
	start := 0
	for i, r := range s {
		switch r {
		case '{', '[', '(':
			depth++
		case '}', ']', ')':
			if depth > 0 {
				depth--
			}
		case ',':
			if depth == 0 {
				parts = append(parts, s[start:i])
				start = i + 1
			}
		}
	}
	parts = append(parts, s[start:])
	return parts
}

// indexTopLevel returns the index of the first `:` at nesting depth 0, or -1.
func indexTopLevel(s, target string) int {
	depth := 0
	for i := 0; i < len(s); i++ {
		switch s[i] {
		case '{', '[', '(':
			depth++
		case '}', ']', ')':
			if depth > 0 {
				depth--
			}
		default:
			if depth == 0 && strings.HasPrefix(s[i:], target) {
				return i
			}
		}
	}
	return -1
}

// buildPropBindings maps parameter names to evaluated prop values, resolving
// each attribute expression against the current component's build-time scope
// (its local props + signals) so `items={props.tocItems}` passed from a client
// parent to a pure-prop static child still resolves to the real value (SSREval
// bindings otherwise see an empty "props"). Handles two patterns:
//  1. Destructured params: function({ items, label }) with <Comp items={...} label={...} />
//  2. Single props object: function(props) with <Comp items={...} label={...} />
//     In this case, we flatten the attrs into top-level bindings so the SSREval
//     can resolve `props.breadcrumbs` by treating "breadcrumbs" as a binding.
func (b *builder) buildPropBindings(paramNames []string, attrs map[string]ast.Expr, fn *ast.FnDecl) map[string]jsvalue.Value {
	bindings := make(map[string]jsvalue.Value)
	props := b.localProps
	if props == nil {
		props = make(valueMap)
	}
	if len(paramNames) == 1 && paramNames[0] == "props" {
		// Single props object pattern evaluate each attribute value
		// and store them as top-level bindings. The SSREval resolves
		// identifiers like "breadcrumbs" from the attrs directly.
		for name, expr := range attrs {
			bindings[name] = b.resolveBindingValue(expr, props)
		}
		return bindings
	}
	// Destructured params pattern. An omitted prop resolves to its declared
	// default (`asChild = false`) or "undefined" so fold decisions match JS.
	for _, name := range paramNames {
		if expr, ok := attrs[name]; ok {
			bindings[name] = b.resolveBindingValue(expr, props)
			continue
		}
		if fn != nil {
			bindings[name] = b.paramDefaultValue(fn, name)
		}
	}
	// Names inside a renamed or nested pattern come from destructuring the
	// props, not from attributes of the same name.
	propsObj := jsvalue.NewObject()
	for _, name := range sortedKeysExpr(attrs) {
		propsObj.Set(name, b.resolveBindingValue(attrs[name], props))
	}
	for name, v := range b.nestedPatternValues(fn, propsObj) {
		bindings[name] = v
	}
	return bindings
}

// resolveBindingValue evaluates a call-site prop expression to its build-time
// value. It resolves through the enclosing component's local props (so a
// `props.foo` passed from a parent resolves), plus signal reads to their
// initial values, falling back to plain const evaluation.
func (b *builder) resolveBindingValue(expr ast.Expr, props valueMap) jsvalue.Value {
	if expr == nil {
		return jsvalue.Undefined()
	}
	return b.constInterp(props).Eval(expr)
}

func (b *builder) buildCallSiteChildSlots(children []ast.JSXChild, parentID string) []SlotNode {
	var result []SlotNode
	for _, child := range children {
		switch c := child.(type) {
		case *ast.JSXElementChild:
			result = append(result, b.buildSlotNodes(c.Element, parentID)...)
		case *ast.JSXFragmentChild:
			result = append(result, b.buildFragmentSlots(c.Fragment, parentID)...)
		case *ast.JSXExprContainer:
			result = append(result, b.buildExprContainerChildren(c, parentID)...)
		case *ast.JSXText:
			if c.Value != "" {
				result = append(result, &StaticHTML{HTML: escape.Text(c.Value)})
			}
		}
	}
	return result
}

// handlerBodiesReferenceProps checks if any handler body references `props.`
func handlerBodiesReferenceProps(handlers []HandlerDecl) bool {
	for _, h := range handlers {
		if strings.Contains(h.Body, "props.") {
			return true
		}
	}
	return false
}

// handlersOrLocalsReferenceProps reports whether any handler body OR any local
// function referenced by a handler accesses props. Local functions (e.g.
// handleChange) may reference props.X even though the handler body that calls
// them only contains the function name.
func handlersOrLocalsReferenceProps(handlers []HandlerDecl, body []ast.Stmt) bool {
	if handlerBodiesReferenceProps(handlers) {
		return true
	}
	locals := collectHandlerLocalFunctions(handlers, body)
	for _, fn := range locals {
		for _, stmt := range fn.Body {
			if stmtReferencesProps(stmt) {
				return true
			}
		}
	}
	return false
}

// compiledRefsProps reports whether any compiled JS string references `props`.
// Effects/memos that read props.X (e.g. controlled-component sync effects like
// `if (props.checked !== undefined) setChecked(props.checked)`) require the
// parent-scope props registration so `props` resolves at runtime.
func compiledRefsProps(js []string) bool {
	for _, s := range js {
		if codeContainsIdent(s, "props") {
			return true
		}
	}
	return false
}

// attrBindingsReferenceProps reports whether any attribute binding reads
// `props` at hydration time.
func attrBindingsReferenceProps(bindings []AttrBinding) bool {
	for _, a := range bindings {
		if codeContainsIdent(a.ExprSource, "props") {
			return true
		}
	}
	return false
}

// signalsReferenceProps reports whether any signal initializer that is emitted
// verbatim (RawInit) references `props`. Signal inits like
// `createSignal(props.defaultOpen !== false)` must resolve `props` at runtime,
// so the props registration must be hoisted even when no handler/effect/memo
// touches props.
func signalsReferenceProps(signals []SignalDecl) bool {
	for _, s := range signals {
		if codeContainsIdent(s.RawInit, "props") {
			return true
		}
	}
	return false
}

// buildChildPropsRegDecl generates a `__krate_props["<id>"]={...}` registration
// that must be evaluated in the PARENT component's scope. Function-valued props
// (local function references like closeNav) are emitted as the bare name so they
// resolve to the parent's live function. Const props that read the parent's own
// props (`items={props.sidebarItems}`) are substituted with the parent's resolved
// literal values so the registration never references an unbound `props`
// (a top-of-tree client component like a docs layout has no registry entry of its
// own). Signal reads (checked={checked1()}) remain live expressions.
func (b *builder) buildChildPropsRegDecl(id string, props map[string]ast.Expr) string {
	return b.childPropsReg(id, props).JS(nil)
}

// childPropsReg builds the registration entries buildChildPropsRegDecl emits.
func (b *builder) childPropsReg(id string, props map[string]ast.Expr) PropsReg {
	reg := PropsReg{ID: id}
	// Keys are emitted in sorted order so the registration (and the hashed
	// hydration bundle) is byte-identical across builds.
	for _, name := range sortedKeysExpr(props) {
		expr := props[name]
		// A CSS scope handle exists only at build time; the child's helper
		// spreads were expanded against it, so it has no run-time value.
		if _, isScope := b.buildTimeScope(expr); isScope {
			continue
		}
		val := b.renderChildPropValue(expr)
		if js, ok := b.serverPropValue(expr); ok {
			val = js
		} else if b.livePropsParam == "props" && b.readsLiveProp(expr) {
			// Forwarding a live prop (`n={props.n}`) must stay a read of the
			// parent's own props getter, not its build-time value, so the
			// grandchild sees updates.
			val = generateExprJS(expr, b.sigMap())
		}
		if b.readsBuildTimeName(val) && !b.referencesSignal(expr) {
			val = b.buildTimePropValue(name, expr)
		}
		if val == "" {
			val = "undefined"
		}
		// A getter keeps a signal-derived prop live: each child read
		// re-evaluates it, so effects and bindings that read props.X track
		// the parent's signals instead of a hydration-time snapshot.
		reg.Entries = append(reg.Entries, PropsRegEntry{Name: name, Value: val, Getter: b.isSignalDerivedProp(expr)})
	}
	return reg
}

// serverPropValue folds a prop a server component passes to a client child to
// a literal. The server component's locals, params and imports exist only at
// build time, so the registration must not reference them.
func (b *builder) serverPropValue(expr ast.Expr) (string, bool) {
	if b.currentNode == nil || b.currentNode.Tier != TierServer {
		return "", false
	}
	v := b.evalValue(expr)
	if v.ContainsUnknown() {
		return "", false
	}
	lit := jsvalue.ToAST(v)
	if lit == nil {
		return "", false
	}
	js := generateExprJS(lit, nil)
	return js, js != ""
}

// readsBuildTimeName reports whether a rendered prop value reads a param or
// local of a build-time-rendered component (see buildTimeNames).
func (b *builder) readsBuildTimeName(js string) bool {
	if len(b.buildTimeNames) == 0 || js == "" {
		return false
	}
	found := false
	scanJSIdents(js, func(name string) {
		if b.buildTimeNames[name] {
			found = true
		}
	})
	return found
}

// buildTimePropValue folds a prop value that reads a build-time-only binding
// to a literal, since the registration runs where that binding does not
// exist. A value with no literal form is reported (KR8353) and registered as
// undefined instead of throwing a ReferenceError during hydration.
func (b *builder) buildTimePropValue(name string, expr ast.Expr) string {
	v := b.evalValue(expr)
	if !v.ContainsUnknown() && !v.IsFunction() && !v.IsJSX() && !v.ContainsJSXNode() {
		if lit := jsvalue.ToAST(v); lit != nil {
			if js := generateExprJS(lit, nil); js != "" {
				return js
			}
		}
	}
	file, raw := "", ""
	if b.ann != nil {
		file, raw = b.ann.ComponentSources[b.buildTimeFn], b.ann.ComponentRaw[b.buildTimeFn]
		if file == "" {
			file = b.ann.SourceFile
		}
	}
	pos := expr.Pos()
	key := file + "\x00" + strconv.Itoa(pos.Line) + ":" + strconv.Itoa(pos.Col) + "\x00" + name
	if !b.warnedBuildTimeProps[key] {
		if b.warnedBuildTimeProps == nil {
			b.warnedBuildTimeProps = make(map[string]bool)
		}
		b.warnedBuildTimeProps[key] = true
		d := diag.New(file, pos.Line, pos.Col,
			"prop "+name+"={"+generateExprJS(expr, nil)+"} passed to a client component reads a value of a component rendered at build time; the build cannot determine it, so the client component gets undefined after hydration",
			"pass a value known at build time (a literal, a module constant or a prop with a literal value), or mark the component that computes the value \"use client\" so it exists in the browser",
			sourceLine(raw, pos.Line))
		d.Severity = diag.SeverityWarning
		b.warnings = append(b.warnings, d.WithCode(diag.CodeBuildTimePropUnknown))
	}
	return "undefined"
}

// isSignalDerivedProp reports whether a call-site prop value reads one of the
// current component's signals (`title={String(count())}`). Functions are live
// references already and synthetic context props are getters themselves.
func (b *builder) isSignalDerivedProp(expr ast.Expr) bool {
	if _, isFn := expr.(*ast.ArrowFn); isFn {
		return false
	}
	return b.referencesSignal(expr)
}

// renderChildPropValue renders a call-site prop value to self-contained JS for a
// __krate_props registration in the current (parent) scope. `props.X` reads that
// resolve to a const value in the parent are inlined as that literal; everything
// else (function identifiers, signal reads, parent-scope locals) is emitted as-is
// since the registration runs in the parent's scope.
func (b *builder) renderChildPropValue(expr ast.Expr) string {
	if expr == nil {
		return ""
	}
	// A module-level constant (e.g. `const items = [{...}]`) has no runtime
	// binding in the hydration IIFE, so inline its value as valid JS source
	// instead of emitting the bare identifier (which would throw ReferenceError).
	// The initializer AST is rendered (not the folded string) so strings stay
	// quoted and arrays/objects stay real literals.
	if id, ok := expr.(*ast.Identifier); ok {
		if u, ok := b.actionURLs[id.Name]; ok {
			return "'" + escape.JSString(u) + "'"
		}
		if init, ok := b.moduleConstInits[id.Name]; ok && init != nil {
			if js := generateExprJS(init, b.sigMap()); js != "" {
				return js
			}
		}
	}
	resolved := resolvePropsMembers(expr, b.localProps, b.sigMap())
	if resolved != nil {
		return generateExprJS(resolved, b.sigMap())
	}
	return generateExprJS(expr, b.sigMap())
}

// resolvePropsMembers rewrites MemberExpr nodes of the form `props.X` into the
// resolved literal AST for X when X is present in the given props map. Returns
// nil (leaving the expression untouched) when no props.X member is resolvable.
func resolvePropsMembers(expr ast.Expr, props valueMap, signals map[string]ast.Expr) ast.Expr {
	// Fast path: the whole expression is props.X.
	if mem, ok := expr.(*ast.MemberExpr); ok {
		if id, ok := mem.Object.(*ast.Identifier); ok && id.Name == "props" {
			if pid, ok := mem.Property.(*ast.Identifier); ok {
				if v, ok := props[pid.Name]; ok {
					if lit := jsvalue.ToAST(v); lit != nil {
						return lit
					}
				}
			}
		}
	}
	sub := &propsMemberSubstituter{props: props, signals: signals}
	return sub.sub(expr)
}

type propsMemberSubstituter struct {
	props   valueMap
	signals map[string]ast.Expr
}

func (s *propsMemberSubstituter) sub(expr ast.Expr) ast.Expr {
	if expr == nil {
		return nil
	}
	switch e := expr.(type) {
	case *ast.MemberExpr:
		if id, ok := e.Object.(*ast.Identifier); ok && id.Name == "props" {
			if pid, ok := e.Property.(*ast.Identifier); ok {
				if v, ok := s.props[pid.Name]; ok {
					if lit := jsvalue.ToAST(v); lit != nil {
						return lit
					}
				}
			}
		}
		return &ast.MemberExpr{Position: e.Position, Object: s.sub(e.Object), Property: e.Property, Computed: e.Computed, Optional: e.Optional}
	case *ast.BinaryExpr:
		return &ast.BinaryExpr{Position: e.Position, Left: s.sub(e.Left), Op: e.Op, Right: s.sub(e.Right)}
	case *ast.ConditionalExpr:
		return &ast.ConditionalExpr{Position: e.Position, Test: s.sub(e.Test), Consequent: s.sub(e.Consequent), Alternate: s.sub(e.Alternate)}
	case *ast.UnaryExpr:
		return &ast.UnaryExpr{Position: e.Position, Op: e.Op, Arg: s.sub(e.Arg), Postfix: e.Postfix}
	case *ast.CallExpr:
		return &ast.CallExpr{Position: e.Position, Callee: s.sub(e.Callee), Args: subExprListGeneric(s, e.Args)}
	case *ast.ArrayExpr:
		return &ast.ArrayExpr{Position: e.Position, Elements: subExprListGeneric(s, e.Elements)}
	case *ast.ObjectExpr:
		out := make([]*ast.ObjectProp, len(e.Properties))
		for i, p := range e.Properties {
			out[i] = cloneObjectProp(p, s.sub)
		}
		return &ast.ObjectExpr{Position: e.Position, Properties: out}
	case *ast.TemplateExpr:
		return &ast.TemplateExpr{Position: e.Position, Parts: subExprListGeneric(s, e.Parts), Raw: e.Raw}
	default:
		return expr
	}
}

func subExprListGeneric(s *propsMemberSubstituter, list []ast.Expr) []ast.Expr {
	out := make([]ast.Expr, len(list))
	for i, e := range list {
		out[i] = s.sub(e)
	}
	return out
}

// readsLiveProp reports whether expr reads a live prop of the component being
// built (see isLivePropRead).
func (b *builder) readsLiveProp(expr ast.Expr) bool {
	found := false
	var walk func(ast.Expr)
	walk = func(e ast.Expr) {
		if e == nil || found {
			return
		}
		switch x := e.(type) {
		case *ast.MemberExpr:
			if b.isLivePropRead(x) {
				found = true
				return
			}
			walk(x.Object)
		case *ast.CallExpr:
			walk(x.Callee)
			for _, a := range x.Args {
				walk(a)
			}
		case *ast.BinaryExpr:
			walk(x.Left)
			walk(x.Right)
		case *ast.UnaryExpr:
			walk(x.Arg)
		case *ast.ParenExpr:
			walk(x.Expr)
		case *ast.ConditionalExpr:
			walk(x.Test)
			walk(x.Consequent)
			walk(x.Alternate)
		case *ast.TemplateExpr:
			for _, p := range x.Parts {
				walk(p)
			}
		case *ast.ArrayExpr:
			for _, el := range x.Elements {
				walk(el)
			}
		}
	}
	walk(expr)
	return found
}

// moduleCallable exposes a module-level helper (a function declaration or a
// const arrow, local or imported) to the constant interpreter, so a call such
// as {shout("hi")} folds into the server HTML. The interpreter only evaluates
// what it can model: a helper that reads the clock, the DOM or any other
// unknown value stays unknown and renders on the client as before.
func (b *builder) moduleCallable(in *jsvalue.Interp, name string, cache map[string]jsvalue.Value) (jsvalue.Value, bool) {
	if v, ok := cache[name]; ok {
		return v, true
	}
	var params []*ast.Param
	var body []ast.Stmt
	var decl any
	switch fn := b.functions[name]; {
	case fn != nil && fnReturnsJSX(fn.Body) && b.ann.Functions[name] != nil:
		// A component is a value (`registry[0].component === Card`), the
		// same one module constants hold; it is not called at build time.
		v := jsvalue.Func(name, func([]jsvalue.Value) jsvalue.Value {
			return jsvalue.Dynamic("component " + name + " is called as a function")
		}).WithDecl(b.ann.Functions[name])
		cache[name] = v
		return v, true
	case fn != nil && !fn.Async && !fn.Generator && !fnReturnsJSX(fn.Body):
		// A package helper (pliny's coreContent, a formatter) folds too: the
		// server renders it in Next.js, and the interpreter leaves what it
		// cannot model unknown, as for the project's own helpers.
		params, body = fn.Params, fn.Body
		decl = b.ann.Functions[name]
	default:
		arrow, ok := b.moduleConstInits[name].(*ast.ArrowFn)
		if !ok || arrow.Async || arrow.Generator || fnReturnsJSX(arrow.Body) {
			return jsvalue.Value{}, false
		}
		params, body = arrow.Params, arrow.Body
	}
	saved := in.Scope
	in.Scope = jsvalue.NewScope(nil)
	v := in.Closure(name, params, body)
	if decl != nil {
		v = v.WithDecl(decl)
	}
	in.Scope = saved
	cache[name] = v
	return v, true
}

// cloneObjectProp copies an object property, keeping every flag (computed,
// getter, quoted key, ...) and mapping its value, and for a computed key its
// key expression, through sub.
func cloneObjectProp(p *ast.ObjectProp, sub func(ast.Expr) ast.Expr) *ast.ObjectProp {
	cp := *p
	if p.Value != nil {
		cp.Value = sub(p.Value)
	}
	if p.Computed && p.KeyExpr != nil {
		cp.KeyExpr = sub(p.KeyExpr)
	}
	return &cp
}

// staticMemberName returns the property name of `x.name` or `x["name"]`.
func staticMemberName(m *ast.MemberExpr) (string, bool) {
	switch p := m.Property.(type) {
	case *ast.Identifier:
		if !m.Computed {
			return p.Name, true
		}
	case *ast.Literal:
		if m.Computed && p.Kind == ast.StringLit {
			return p.Value, true
		}
	}
	return "", false
}

// sameValueMap reports whether a and b are the same map.
func sameValueMap(a, b valueMap) bool {
	return a != nil && b != nil && reflect.ValueOf(a).Pointer() == reflect.ValueOf(b).Pointer()
}

// patternOnly returns the nested pattern at the start of s without the
// default value that follows it (`[a, ...rest] = []` gives `[a, ...rest]`).
func patternOnly(s string) string {
	depth := 0
	for i, r := range s {
		switch r {
		case '{', '[', '(':
			depth++
		case '}', ']', ')':
			depth--
			if depth == 0 {
				return s[:i+1]
			}
		}
	}
	return s
}
