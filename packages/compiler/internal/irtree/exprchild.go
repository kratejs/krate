package irtree

import (
	"strings"

	"github.com/kratejs/krate/packages/compiler/ast"
	"github.com/kratejs/krate/packages/compiler/internal/jsvalue"
)

// buildExprContainerChildrenMode routes a {expr} JSX container child to the
// correct slot type. When `doEscape` is true the statically-evaluated result is
// HTML-escaped because it sits in a JSX text position (a template literal like
// <Code>{`function App() { return <h1>...</h1>; }`}</Code> must not leak real
// markup). Meta content passes doEscape=false so inline scripts stay raw.
//
// The routes are tried in order: JSX values (including substituted context
// values and folded React structural helpers), children placeholders, CSS
// signal live text, control flow (lists, ternaries, guards, JSX arrays), then
// a static value or a hydration binding.
func (b *builder) buildExprContainerChildrenMode(ec *ast.JSXExprContainer, parentID string, doEscape bool) []SlotNode {
	expr := ec.Expression
	if expr == nil {
		return nil
	}
	// A spread child `{...kids}` renders the array like `{kids}`.
	if sp, ok := expr.(*ast.UnaryExpr); ok && sp.Op == "..." && !sp.Postfix && sp.Arg != nil {
		expr = sp.Arg
	}
	if nodes, ok := b.jsxValueChild(expr, parentID, doEscape); ok {
		return nodes
	}
	if nodes, ok := b.moduleJSXChild(expr, parentID, doEscape); ok {
		return nodes
	}
	if isChildrenPlaceholder(expr) || (isChildrenFallback(expr) && callSiteChildrenGiven(b.ownChildren)) {
		// `{props.children || "Copy"}` with children given renders them.
		b.recordChildrenContext()
		return []SlotNode{&ChildrenSlot{}}
	}
	if b.isCSSLiveText(expr) {
		return []SlotNode{&StaticHTML{HTML: `<span class="krc-live"></span>`}}
	}
	if nodes, ok := b.controlFlowChild(expr, parentID, doEscape); ok {
		return nodes
	}
	if !b.referencesSignal(expr) {
		return b.nonReactiveChild(expr, parentID, doEscape)
	}
	// A derived value holding JSX renders like the equivalent inline
	// conditional (server markup and updates included).
	if name := b.extractSignalName(expr); name != "" && b.derivedJSXDepth < 4 {
		if inlined, ok := b.derivedJSXChild(name); ok {
			b.derivedJSXDepth++
			defer func() { b.derivedJSXDepth-- }()
			return b.exprChild(inlined, parentID, doEscape)
		}
	}
	// Simple signal read: {count()}
	if isSimpleSignalRead(expr) && !b.signalHoldsJSX(b.extractSignalName(expr)) {
		if slot := b.buildTextSlot(expr, parentID); slot != nil {
			return []SlotNode{slot}
		}
		// A call to an ordinary function (`fmt(count())`) is not a getter;
		// it is a reactive expression, never a dropped child.
	}
	// Complex expression (binary, member chain, template, etc.).
	return []SlotNode{b.buildExprSlot(expr, parentID)}
}

// exprChild builds a sub-expression as a container child.
func (b *builder) exprChild(expr ast.Expr, parentID string, doEscape bool) []SlotNode {
	return b.buildExprContainerChildrenMode(&ast.JSXExprContainer{Expression: expr}, parentID, doEscape)
}

// jsxValueChild handles children that are, or resolve to, JSX: a JSX node
// produced by a build-time substitution (e.g. the child injected by
// Children.map), an active dynamic context value, and React structural
// helpers that fold when their inputs are statically known.
func (b *builder) jsxValueChild(expr ast.Expr, parentID string, doEscape bool) ([]SlotNode, bool) {
	switch e := expr.(type) {
	case *ast.JSXElement:
		return b.buildSlotNodes(e, parentID), true
	case *ast.JSXFragment:
		return b.buildFragmentSlots(e, parentID), true
	}
	if content, container, ok := portalCall(expr); ok {
		return b.buildPortal(content, container, expr.Pos(), parentID), true
	}
	if v, ok := b.activeContextValue(expr); ok {
		var slots []SlotNode
		if slot := b.buildTextSlot(v, parentID); slot != nil {
			slots = []SlotNode{slot}
		} else {
			slots = b.exprChild(v, parentID, doEscape)
		}
		// A value forwarded through a getter prop has no signal to resolve
		// its SSR text from; use the provider's build-time initial.
		if ctx, found := contextReadTarget(expr); found {
			if initial, known := b.contextInitials[ctx]; known {
				if text, ok := childText(initial); ok {
					for _, s := range slots {
						switch t := s.(type) {
						case *TextSlot:
							if t.Initial == "" {
								t.Initial = text
							}
						case *ExprSlot:
							if t.Initial == "" {
								t.Initial = text
							}
						}
					}
				}
			}
		}
		return slots, true
	}
	if resolved, ok := b.resolveChildrenArg(expr); ok {
		expr = resolved
	}
	folded, ok := foldStructuralReact(expr)
	if !ok {
		return nil, false
	}
	switch f := folded.(type) {
	case *ast.JSXElement:
		return b.buildSlotNodes(f, parentID), true
	case *ast.JSXFragment:
		return b.buildFragmentSlots(f, parentID), true
	case *ast.ArrayExpr:
		frag := &ast.JSXFragment{}
		for _, el := range f.Elements {
			switch e := el.(type) {
			case *ast.JSXElement:
				frag.Children = append(frag.Children, &ast.JSXElementChild{Element: e})
			case *ast.JSXFragment:
				frag.Children = append(frag.Children, &ast.JSXFragmentChild{Fragment: e})
			default:
				frag.Children = append(frag.Children, &ast.JSXExprContainer{Expression: e})
			}
		}
		return b.buildFragmentSlots(frag, parentID), true
	}
	return b.exprChild(folded, parentID, doEscape), true
}

// isChildrenFallback reports `{props.children || x}` and `{children ?? x}`.
func isChildrenFallback(expr ast.Expr) bool {
	bin, ok := unwrapTypeWrappers(expr).(*ast.BinaryExpr)
	return ok && (bin.Op == "||" || bin.Op == "??") && isChildrenPlaceholder(unwrapTypeWrappers(bin.Left))
}

// callSiteChildrenGiven reports call-site children that are certainly
// present: an element or non-blank text. Expression children may be empty.
func callSiteChildrenGiven(children []ast.JSXChild) bool {
	for _, c := range children {
		switch c := c.(type) {
		case *ast.JSXElementChild, *ast.JSXFragmentChild:
			return true
		case *ast.JSXText:
			if strings.TrimSpace(c.Value) != "" {
				return true
			}
		}
	}
	return false
}

// isChildrenPlaceholder reports `{children}` and `{props.children}`, the
// layout children placeholder.
func isChildrenPlaceholder(expr ast.Expr) bool {
	switch e := expr.(type) {
	case *ast.Identifier:
		return e.Name == "children"
	case *ast.MemberExpr:
		id, ok := e.Object.(*ast.Identifier)
		if !ok || id.Name != "props" {
			return false
		}
		pid, ok := e.Property.(*ast.Identifier)
		return ok && pid.Name == "children"
	}
	return false
}

// isCSSLiveText reports CSS signal live text, rendered with zero JS through
// the inherited `--krate-current` custom property (`.krc-live::after`): a
// bare `{getter()}` read of a compiled scope, or `{scope.current()}` on a
// scope handle (which marks the scope as needing live text).
func (b *builder) isCSSLiveText(expr ast.Expr) bool {
	if b.cssSignals != nil && b.cssSignals.OK() {
		if _, ok := b.cssSignals.MatchText(expr); ok {
			return true
		}
	}
	if name, ref, _, ok := b.helperCall(expr); ok && name == "current" {
		ref.scope.LiveText = true
		return true
	}
	return false
}

// controlFlowChild handles children that choose or repeat JSX: `.map()`
// lists (always resolved at build time when possible), ternaries and boolean
// guards with JSX branches, and array literals holding JSX.
func (b *builder) controlFlowChild(expr ast.Expr, parentID string, doEscape bool) ([]SlotNode, bool) {
	// Array.from({ length: 3 }, fn) with a source known at build time renders
	// its rows like [..].map(fn); over runtime data it stays an expression.
	if mapped, ok := arrayFromMapCall(expr); ok && b.resolveArrayLiteralExpr(mapped) != nil {
		expr = mapped
	}
	if isFlatMapCall(expr) {
		if nodes, ok := b.buildStaticFlatMapSlots(expr, parentID); ok {
			return nodes, true
		}
	}
	if isMapCall(expr) {
		return b.buildMapSlots(expr, parentID), true
	}
	// Ternaries are checked BEFORE the static value path, otherwise
	// unresolved variables (e.g. title, showCopy from props) make evalConst
	// fall through to a null alternate and emit "null". A statically-known
	// test builds the winning branch directly so SSR renders real content.
	if cond, ok := expr.(*ast.ConditionalExpr); ok {
		if nodes := b.tryResolveConditional(cond, parentID); len(nodes) > 0 {
			return nodes, true
		}
		if merged, ok := b.mergeSameTypeBranches(cond); ok {
			return b.buildSlotNodes(merged, parentID), true
		}
		if isTernaryWithJSX(expr) {
			return []SlotNode{b.buildConditionalSlot(expr, parentID)}, true
		}
	}
	// {left && <A/>} and {left || <A/>}: the static-value path cannot
	// serialize JSX, so guards go through the conditional-slot machinery.
	// Statically-known tests fold to the winning branch; reactive guards
	// become hidable ConditionalSlots.
	if bin, ok := expr.(*ast.BinaryExpr); ok && (bin.Op == "&&" || bin.Op == "||") && hasJSXInExpr(bin.Right) {
		if nodes, resolved := b.tryResolveGuard(bin, parentID); resolved {
			return nodes, true
		}
		return []SlotNode{b.buildGuardSlot(bin, parentID)}, true
	}
	// React flattens arrays in child position: render each element in order.
	if arr, ok := expr.(*ast.ArrayExpr); ok && arrayHasJSX(arr) {
		var nodes []SlotNode
		for _, el := range arr.Elements {
			if el != nil {
				nodes = append(nodes, b.exprChild(el, parentID, doEscape)...)
			}
		}
		return nodes, true
	}
	return nil, false
}

// nonReactiveChild renders a child that reads no signal: statically when its
// value is known at build time (with React child semantics), otherwise as a
// hydration expression slot.
func (b *builder) nonReactiveChild(expr ast.Expr, parentID string, doEscape bool) []SlotNode {
	if nodes, ok := b.inertJSXPropChild(expr, parentID); ok {
		return nodes
	}
	id, isIdent := expr.(*ast.Identifier)
	if !isIdent {
		v := b.evalValue(expr)
		if nodes, ok := staticChildNodes(v, doEscape); ok {
			return nodes
		}
		if nodes, ok := b.jsxNodeValueChild(v, parentID, doEscape); ok {
			return nodes
		}
		return []SlotNode{b.buildExprSlot(expr, parentID)}
	}
	// A for-loop-built JSX array (components like OTPField render their
	// imperatively-pushed element lists).
	if nodes := b.tryResolveForLoopArray(expr, parentID); len(nodes) > 0 {
		return nodes
	}
	// Module-level constants and folded locals have known values: render them
	// statically instead of a hydration binding to an out-of-scope identifier.
	// Anything else must be evaluated at hydration time, or evalConst would
	// render the variable name as literal text.
	if id.Name != "children" {
		if v, isConst := b.moduleConsts[id.Name]; isConst {
			if nodes, ok := staticChildNodes(v, doEscape); ok {
				return nodes
			}
		}
		if v, ok := b.localProps[id.Name]; ok {
			if nodes, ok := staticChildNodes(v, doEscape); ok {
				return nodes
			}
		}
	}
	return []SlotNode{b.buildExprSlot(expr, parentID)}
}

// jsxNodeValueChild renders a build-time value that holds JSX kept as source
// (an element read out of a module constant: `{item.icon}`) the way the same
// JSX written in place renders. Text and numbers in an array render as text.
// It declines when the value is not fully known or the JSX reads a name the
// component binds differently.
func (b *builder) jsxNodeValueChild(v jsvalue.Value, parentID string, doEscape bool) ([]SlotNode, bool) {
	if !v.ContainsJSXNode() || v.ContainsUnknown() {
		return nil, false
	}
	var parts []ast.Expr
	var collect func(v jsvalue.Value) bool
	collect = func(v jsvalue.Value) bool {
		switch v.Kind() {
		case jsvalue.KindUndefined, jsvalue.KindNull, jsvalue.KindBool:
			return true
		case jsvalue.KindJSX:
			src, ok := v.JSXSource()
			if !ok || b.capturedAtUse(src, map[string]bool{}, false) {
				return false
			}
			parts = append(parts, src)
			return true
		case jsvalue.KindArray:
			for _, el := range v.Elems() {
				if !collect(el) {
					return false
				}
			}
			return true
		case jsvalue.KindString, jsvalue.KindNumber:
			parts = append(parts, jsvalue.ToAST(v))
			return true
		}
		return false
	}
	if !collect(v) {
		return nil, false
	}
	var nodes []SlotNode
	for _, p := range parts {
		nodes = append(nodes, b.exprChild(p, parentID, doEscape)...)
	}
	return nodes, true
}

// inertJSXPropChild renders a JSX prop read (`{props.icon}`) in place when the
// call-site JSX holds only markup, literals and components: it reads nothing
// from the caller and has no handlers, so it renders the same where it is
// read and needs no hydration slot.
func (b *builder) inertJSXPropChild(expr ast.Expr, parentID string) ([]SlotNode, bool) {
	p, ok := b.jsxPropRead(expr)
	if !ok || !b.inertJSX(p.expr) {
		return nil, false
	}
	return b.exprChild(p.expr, parentID, true), true
}

// inertJSX reports whether expr is JSX (or a literal) built only from
// elements, known components, literal attribute values and text.
func (b *builder) inertJSX(expr ast.Expr) bool {
	switch e := unwrapTypeWrappers(expr).(type) {
	case *ast.Literal:
		return true
	case *ast.JSXElement:
		if e.Opening == nil {
			return false
		}
		name := e.Opening.Name
		if name != "" && name[0] >= 'A' && name[0] <= 'Z' && b.functions[name] == nil {
			return false
		}
		for _, a := range e.Opening.Attributes {
			if a == nil || a.Spread || a.Name == "ref" || a.Name == "key" || isOnEvent(a.Name) {
				return false
			}
			if a.Value != nil && !b.inertJSX(a.Value) && !inertObject(a.Value) {
				return false
			}
		}
		return b.inertJSXChildren(e.Children)
	case *ast.JSXFragment:
		return b.inertJSXChildren(e.Children)
	}
	return false
}

func (b *builder) inertJSXChildren(children []ast.JSXChild) bool {
	for _, c := range children {
		switch c := c.(type) {
		case *ast.JSXText:
		case *ast.JSXElementChild:
			if !b.inertJSX(c.Element) {
				return false
			}
		case *ast.JSXFragmentChild:
			if !b.inertJSX(c.Fragment) {
				return false
			}
		case *ast.JSXExprContainer:
			if c.Expression != nil && !b.inertJSX(c.Expression) {
				return false
			}
		default:
			return false
		}
	}
	return true
}

// inertObject reports an object literal of literal values, such as the
// `{__html: "..."}` a compiled icon carries.
func inertObject(expr ast.Expr) bool {
	obj, ok := unwrapTypeWrappers(expr).(*ast.ObjectExpr)
	if !ok {
		return false
	}
	for _, p := range obj.Properties {
		if p == nil || p.Spread || p.Method || p.Computed || p.Shorthand {
			return false
		}
		if _, lit := unwrapTypeWrappers(p.Value).(*ast.Literal); !lit {
			return false
		}
	}
	return true
}
