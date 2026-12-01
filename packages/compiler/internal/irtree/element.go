package irtree

import (
	"sort"
	"strings"

	"github.com/kratejs/krate/packages/compiler/ast"
	"github.com/kratejs/krate/packages/compiler/internal/diag"
	"github.com/kratejs/krate/packages/compiler/internal/escape"
	"github.com/kratejs/krate/packages/compiler/internal/htmlspec"
	"github.com/kratejs/krate/packages/compiler/internal/jsvalue"
)

// buildStaticElementSlots builds an intrinsic HTML element. When the element
// has component or dynamic children, the result is split:
//
//	[StaticHTML(opening+pre), ComponentSlot, StaticHTML(post+closing)]
//
// When all children are static, it returns a single StaticHTML.
func (b *builder) buildStaticElementSlots(el *ast.JSXElement, parentID string) []SlotNode {
	logicalID := joinSlotID(parentID, b.nextElementTag(el.Opening.Name, parentID))
	id := b.assignSlotID(logicalID)
	b.addMarkupErrs(CheckElementMarkup(el, func(pos ast.Pos, msg, hint string) error {
		return b.diagAt(pos, diag.SeverityError, msg, hint)
	}))
	tag := el.Opening.Name

	// dangerouslySetInnerHTML={{__html: "..."}} injects raw, pre-rendered HTML
	// (e.g. build-time markdown). When statically resolvable, the whole element
	// becomes a single StaticHTML slot so the value is never HTML-escaped.
	if rawHTML, htmlExpr, ok := b.evalInnerHTMLAttr(el); ok {
		// A value that reads state is rendered once for SSR and rebound so
		// later changes replace the content.
		var bindings []AttrBinding
		if b.referencesSignal(htmlExpr) {
			bindings = append(bindings, AttrBinding{
				ElementSlotID: id,
				AttrName:      InnerHTMLAttr,
				ExprSource:    generateExprJS(htmlExpr, b.sigMap()),
				Initial:       rawHTML,
				InitialExpr:   htmlExpr,
			})
			b.pendingAttrs = append(b.pendingAttrs, bindings...)
		}
		openingTag := b.buildElementOpening(el, nil, bindings, nil, string(id))
		return []SlotNode{&StaticHTML{HTML: openingTag + ">" + rawHTML + "</" + el.Opening.Name + ">"}}
	}

	b.warnEventsAndForms(el)
	handlers, attrs, refs := b.elementBindings(el, id)
	// Accumulate the bindings for the component node.
	b.pendingHandlers = append(b.pendingHandlers, handlers...)
	b.pendingAttrs = append(b.pendingAttrs, attrs...)
	b.pendingRefs = append(b.pendingRefs, refs...)

	// A <select value>/<select defaultValue> marks its matching options
	// selected; the selection is visible to options built below it.
	if tag == "select" {
		sel, _ := SelectSelection(el, b.evalAttrConst)
		b.selectStack = append(b.selectStack, sel)
		defer func() { b.selectStack = b.selectStack[:len(b.selectStack)-1] }()
	}

	if tag == "svg" {
		b.svgDepth++
		defer func() { b.svgDepth-- }()
	}
	if tag == "foreignObject" {
		// Content of a foreignObject is HTML again.
		saved := b.svgDepth
		b.svgDepth = 0
		defer func() { b.svgDepth = saved }()
	}
	children := b.elementChildren(el, id)
	if len(el.Children) == 0 && b.spreadForwardsChildren(el) {
		// `<a {...rest} />` renders the call-site children, as React's props
		// object carries them.
		b.recordChildrenContext()
		children = []SlotNode{&ChildrenSlot{}}
	}
	openingTag := b.buildElementOpening(el, handlers, attrs, refs, string(id))
	return assembleElement(el, openingTag, children)
}

// spreadForwardsChildren reports whether el spreads a rest or props
// parameter while the component was given call-site children.
func (b *builder) spreadForwardsChildren(el *ast.JSXElement) bool {
	if len(b.callSiteChildren) == 0 {
		return false
	}
	for _, a := range el.Opening.Attributes {
		if a != nil && a.Spread && b.restAttrs(a.Value) != nil {
			return true
		}
	}
	return false
}

// elementBindings collects an element's event handlers, dynamic attribute
// bindings and refs. A spread whose value is a known rest parameter or a
// build-time object is expanded first, so forwarded props reach the element;
// any other spread is reported, since its attributes cannot be rendered.
func (b *builder) elementBindings(el *ast.JSXElement, id SlotID) (handlers []HandlerDecl, attrs []AttrBinding, refs []RefBinding) {
	attributes, _ := b.expandForwardedSpreadAttrs(el.Opening.Attributes)
	for _, attr := range attributes {
		if attr.Spread {
			// A spread with no build-time attribute list (a hook result, a
			// conditional object) is applied by the runtime and re-applied
			// when the state it reads changes.
			if attr.Value != nil && !isScopeHelperExpr(attr.Value) && b.locateOnly == 0 {
				attrs = append(attrs, AttrBinding{
					ElementSlotID: id,
					AttrName:      SpreadAttr,
					ExprSource:    generateExprJS(attr.Value, b.sigMap()),
					InitialExpr:   attr.Value,
				})
			}
			continue
		}
		// React-only directives (key, suppressHydrationWarning) carry no DOM
		// meaning and must not become attributes or hydration bindings.
		if isReactDirectiveAttr(attr.Name) || shadowedFormDefault(attributes, attr.Name) {
			continue
		}
		switch {
		case attr.Name == "ref":
			if rb, ok := b.refBinding(attr, id); ok {
				refs = append(refs, rb)
			}
		case isOnEvent(attr.Name):
			if h := b.buildHandlerDecl(attr, string(id)); h != nil {
				handlers = append(handlers, *h)
			}
		case isFormActionAttr(attr.Name) && attr.Value != nil && b.isFunctionAction(attr.Value):
			// React 19 function actions run through the runtime submit
			// listener; the value is bound to the element, not rendered.
			if rb, ok := b.formActionBinding(attr, id); ok {
				refs = append(refs, rb)
			}
		case isAttrBinding(attr):
			if a := b.buildAttrBinding(attr, string(id)); a != nil {
				attrs = append(attrs, *a)
			} else if a := b.customElementPropBinding(el.Opening.Name, attr, id); a != nil {
				attrs = append(attrs, *a)
			}
		case attr.Value != nil && htmlspec.IsCustomElement(el.Opening.Name):
			if a := b.customElementPropBinding(el.Opening.Name, attr, id); a != nil {
				attrs = append(attrs, *a)
			}
		}
	}
	// A constant controlled value (value="x" with an onChange) still makes
	// the field controlled: hydrate it so edits snap back, as in React.
	if len(handlers) > 0 {
		attrs = append(attrs, b.constantControlBindings(el.Opening.Name, attributes, id, attrs)...)
	}
	return handlers, attrs, refs
}

// customElementPropBinding binds an attribute of a custom element whose value
// is an object, array or function. React 19 renders no attribute for those
// (the HTML omits them), and the client sets them as properties, so the value
// is applied by the hydration code.
func (b *builder) customElementPropBinding(tag string, attr *ast.JSXAttr, id SlotID) *AttrBinding {
	if !htmlspec.IsCustomElement(tag) || attr.Value == nil || b.locateOnly > 0 {
		return nil
	}
	switch b.evalValue(attr.Value).Kind() {
	case jsvalue.KindObject, jsvalue.KindArray, jsvalue.KindFunction:
	default:
		return nil
	}
	js := generateExprJS(attr.Value, b.sigMap())
	if js == "" {
		return nil
	}
	return &AttrBinding{ElementSlotID: id, AttrName: ast.HTMLAttrName(attr.Name), ExprSource: js, HydrateOnly: true}
}

// refCallbackReads lists the reactive values (state and derived render
// values) an inline callback ref reads anywhere in its body, sorted.
func (b *builder) refCallbackReads(fn *ast.ArrowFn, js string) []string {
	own := map[string]bool{}
	for _, n := range functionScopeNames(fn.Params, fn.Body) {
		own[n] = true
	}
	var reads []string
	for name := range b.sigMap() {
		if !own[name] && b.isSignalName(name) && codeContainsIdent(js, name) {
			reads = append(reads, name)
		}
	}
	sort.Strings(reads)
	return reads
}

// constantControlBindings returns hydration-only bindings for statically
// known value/checked props on form controls.
func (b *builder) constantControlBindings(tag string, attributes []*ast.JSXAttr, id SlotID, have []AttrBinding) []AttrBinding {
	if tag != "input" && tag != "textarea" && tag != "select" {
		return nil
	}
	inputType := ""
	for _, attr := range attributes {
		if attr != nil && attr.Name == "type" {
			if lit, ok := attr.Value.(*ast.Literal); ok && lit.Kind == ast.StringLit {
				inputType = strings.ToLower(lit.Value)
			}
		}
	}
	var out []AttrBinding
	for _, attr := range attributes {
		if attr == nil || attr.Spread || attr.Value == nil || (attr.Name != "value" && attr.Name != "checked") {
			continue
		}
		// A checkbox/radio/button value is data, not edited state.
		if attr.Name == "value" && tag == "input" && formReadOnlyValueTypes[inputType] {
			continue
		}
		// Only literals: an identifier or prop that folds at build time may
		// still be live (a forwarded prop) and is bound elsewhere.
		if _, ok := attr.Value.(*ast.Literal); !ok || isUndefinedExpr(attr.Value) {
			continue
		}
		bound := false
		for _, a := range have {
			if a.AttrName == attr.Name && a.Prop == "" {
				bound = true
			}
		}
		if bound {
			continue
		}
		js := generateExprJS(attr.Value, b.sigMap())
		if js == "" {
			continue
		}
		out = append(out, AttrBinding{ElementSlotID: id, AttrName: attr.Name, ExprSource: js, HydrateOnly: true})
	}
	return out
}

// refBinding lowers a `ref` attribute to its hydration binding.
func (b *builder) refBinding(attr *ast.JSXAttr, id SlotID) (RefBinding, bool) {
	if attr.Value == nil {
		return RefBinding{}, false
	}
	// String refs are unsupported (KR5003) and ignored.
	if lit, ok := attr.Value.(*ast.Literal); ok && lit.Kind == ast.StringLit {
		return RefBinding{}, false
	}
	// Callback ref: ref={(el) => {...}}. The arrow function is the callback
	// itself - it receives the mounted element directly (React-style).
	if fn, ok := attr.Value.(*ast.ArrowFn); ok {
		cb := renderArrowFn(fn, b.sigMap())
		if cb == "" {
			return RefBinding{}, false
		}
		// React creates a new inline callback every render: the old one is
		// called with null and the new one with the node, each seeing the
		// state of its own render. Re-bind when a signal the callback reads
		// changes, and give each callback a snapshot of those signals by
		// shadowing their getters.
		if reads := b.refCallbackReads(fn, cb); len(reads) > 0 {
			args := make([]string, len(reads))
			for i, r := range reads {
				args[i] = "(v=>()=>v)(" + r + "())"
			}
			cb = "((" + strings.Join(reads, ",") + ")=>" + cb + ")(" + strings.Join(args, ",") + ")"
		}
		return RefBinding{ElementSlotID: id, Callback: cb}, true
	}
	target := generateExprJS(attr.Value, b.sigMap())
	if target == "" {
		return RefBinding{}, false
	}
	// ref={fnName} where fnName is a function declared in this component is
	// a callback ref: kbindRef INVOKES it with the mounted element. An
	// assignment target would emit el=>{fnName=el;} and overwrite the
	// function variable.
	if refID, ok := attr.Value.(*ast.Identifier); ok && b.refCallbackVars != nil && b.refCallbackVars[refID.Name] {
		return RefBinding{ElementSlotID: id, Callback: refID.Name}, true
	}
	// An identifier or member ref (`ref={inputRef}`, a forwarded
	// `ref={props.ref}`) may be a `{current}` object, a callback, or a plain
	// variable: the adaptive setter handles all three.
	switch attr.Value.(type) {
	case *ast.Identifier, *ast.MemberExpr:
		return RefBinding{ElementSlotID: id, Target: target, Adaptive: true}, true
	}
	// Any other expression (a useCallback getter read as `cb()`, a
	// conditional) evaluates to the ref value; it is re-read reactively, so a
	// changed callback identity detaches the old ref and attaches the new.
	return RefBinding{ElementSlotID: id, Callback: target}, true
}

// elementChildren builds an element's children. JSX text is decoded by the
// parser, so it is escaped here; raw-text elements (script/style) keep their
// content verbatim with only the closing-tag sequence neutralized. A
// <textarea value/defaultValue> renders the value as its content.
func (b *builder) elementChildren(el *ast.JSXElement, id SlotID) []SlotNode {
	tag := el.Opening.Name
	rawText := htmlspec.IsRawText(tag)
	var children []SlotNode
	for _, child := range el.Children {
		switch c := child.(type) {
		case *ast.JSXText:
			if c.Value == "" {
				continue
			}
			if rawText {
				children = append(children, &StaticHTML{HTML: htmlspec.RawText(tag, c.Value)})
			} else {
				children = append(children, &StaticHTML{HTML: escape.Text(c.Value)})
			}
		case *ast.JSXExprContainer:
			if !rawText {
				children = append(children, b.buildExprContainerChildren(c, string(id))...)
				continue
			}
			for _, n := range b.buildMetaExprContainerChildren(c, string(id)) {
				if st, ok := n.(*StaticHTML); ok {
					children = append(children, &StaticHTML{HTML: htmlspec.RawText(tag, st.HTML)})
				} else {
					children = append(children, n)
				}
			}
		case *ast.JSXElementChild:
			children = append(children, b.buildSlotNodes(c.Element, string(id))...)
		case *ast.JSXFragmentChild:
			children = append(children, b.buildFragmentSlots(c.Fragment, string(id))...)
		}
	}
	if tag == "textarea" {
		if content, ok := TextareaValue(el, b.evalAttrConst); ok {
			children = []SlotNode{&StaticHTML{HTML: content}}
		}
	}
	if len(children) > 0 {
		if st, ok := children[0].(*StaticHTML); ok {
			if fixed := PreserveLeadingNewline(tag, st.HTML); fixed != st.HTML {
				children[0] = &StaticHTML{HTML: fixed}
			}
		}
	}
	return children
}

// assembleElement joins an element's opening tag, children and closing tag,
// splitting into StaticHTML segments around dynamic children. Void elements
// never get children or a closing tag (children on a void element are
// reported by CheckElementMarkup); other self-closing elements need an
// explicit closing tag.
func assembleElement(el *ast.JSXElement, openingTag string, children []SlotNode) []SlotNode {
	tag := el.Opening.Name
	closingTag := "</" + tag + ">"
	if htmlspec.IsVoid(tag) {
		return []SlotNode{&StaticHTML{HTML: openingTag + " />"}}
	}
	if el.Opening.SelfClosing && len(children) == 0 {
		return []SlotNode{&StaticHTML{HTML: openingTag + "></" + tag + ">"}}
	}
	var result []SlotNode
	var buf strings.Builder
	buf.WriteString(openingTag)
	buf.WriteByte('>')
	for _, child := range children {
		switch c := child.(type) {
		case nil:
		case *StaticHTML:
			buf.WriteString(c.HTML)
		case *ChildrenSlot:
			buf.WriteString("<!--__children__-->")
		default:
			// Flush the static prefix, then the dynamic child.
			result = append(result, &StaticHTML{HTML: buf.String()})
			buf.Reset()
			result = append(result, child)
		}
	}
	buf.WriteString(closingTag)
	return append(result, &StaticHTML{HTML: buf.String()})
}
