// Package motionjsx compiles the motion elements of @krate/motion.
//
// Hook point: the bundler, right after a module is parsed and before the
// React rewrite (bundler.resolveTSXModule), like scene3d. Every
// `<motion.div ...>` (also `m.div` and the `motion.create(X)` components of
// the module) becomes the plain element it stands for:
//
//	<div {...dom props} ref={__kmRef(() => ({ ...motion props }), ref, scope, "div")}
//	     style={untrack(() => __kmStyle(style, __kmTarget(initial, animate, ...)))}>
//
// so the rest of the pipeline sees an ordinary element: its attributes,
// events, children, conditionals and lists compile as usual. The style
// helpers are added to the module; the build evaluates them into the static
// HTML (the element is rendered in its initial state) and the hydration
// script runs them once without subscribing. The ref creates the element's
// animation node in the browser; its props getter is read in an effect, so a
// prop that reads a signal re-animates when the signal changes.
//
// AnimatePresence, MotionConfig, LayoutGroup and LazyMotion stay components
// (they give elements in other components their context); the elements this
// module writes inside them get the provider's scope directly, created once at
// the top of the component (`const __kmS1 = __kmScope("presence", ...)`).
package motionjsx

import (
	"reflect"
	"strconv"
	"strings"

	"github.com/kratejs/krate/packages/compiler/ast"
	"github.com/kratejs/krate/packages/compiler/internal/lexer"
	"github.com/kratejs/krate/packages/compiler/internal/parser"
)

// Module names the rewrite reads and imports.
const (
	Module       = "@krate/motion"
	EngineModule = "@krate/motion/engine"
	DragModule   = "@krate/motion/engine/drag"
	GestureMod   = "@krate/motion/engine/gestures"
	LayoutModule = "@krate/motion/engine/layout"
	RuntimeMod   = "@krate/runtime"
)

// Mentions reports whether a module can contain motion elements.
func Mentions(src string) bool { return strings.Contains(src, Module) }

var providerKinds = map[string]string{
	"AnimatePresence": "presence",
	"MotionConfig":    "config",
	"LayoutGroup":     "group",
	"LazyMotion":      "lazy",
}

var lowercaseSVG = map[string]bool{
	"animate": true, "circle": true, "defs": true, "desc": true, "ellipse": true, "g": true, "image": true, "line": true,
	"filter": true, "marker": true, "mask": true, "metadata": true, "path": true, "pattern": true, "polygon": true,
	"polyline": true, "rect": true, "stop": true, "switch": true, "symbol": true, "svg": true, "text": true,
	"tspan": true, "use": true, "view": true,
}

var motionPropNames = map[string]bool{
	"animate": true, "exit": true, "variants": true, "initial": true, "values": true, "transition": true,
	"transformTemplate": true, "custom": true, "inherit": true, "onBeforeLayoutMeasure": true,
	"onAnimationStart": true, "onAnimationComplete": true, "onUpdate": true, "onDragStart": true, "onDrag": true,
	"onDragEnd": true, "onMeasureDragConstraints": true, "onDirectionLock": true, "onDragTransitionEnd": true,
	"_dragX": true, "_dragY": true, "onHoverStart": true, "onHoverEnd": true, "onViewportEnter": true,
	"onViewportLeave": true, "globalTapTarget": true, "ignoreStrict": true, "viewport": true,
}

// IsMotionProp reports whether a prop configures the animation instead of
// being an attribute of the element (framer-motion's isValidMotionProp).
func IsMotionProp(name string) bool {
	return strings.HasPrefix(name, "while") ||
		(strings.HasPrefix(name, "drag") && name != "draggable") ||
		strings.HasPrefix(name, "layout") ||
		strings.HasPrefix(name, "onTap") ||
		strings.HasPrefix(name, "onPan") ||
		strings.HasPrefix(name, "onLayout") ||
		motionPropNames[name]
}

// isGestureProp reports whether a prop needs the hover, tap, focus or
// in-view feature.
func isGestureProp(name string) bool {
	switch name {
	case "whileHover", "onHoverStart", "onHoverEnd", "whileTap", "onTap", "onTapStart", "onTapCancel", "whileFocus", "whileInView", "onViewportEnter", "onViewportLeave":
		return true
	}
	return false
}

func isSVGTag(tag string) bool {
	if strings.Contains(tag, "-") {
		return false
	}
	if lowercaseSVG[tag] {
		return true
	}
	return strings.ToLower(tag) != tag
}

type created struct {
	tag  string   // an element name ("div") or a component name
	comp ast.Expr // the component, for motion.create(Component)
}

type rewriter struct {
	motion      map[string]bool // local name of motion or m: true for motion (strict), false for m
	providers   map[string]string
	created     map[string]created
	changed     bool
	usedDrag    bool
	usedLayout  bool
	usedGesture bool
	usedCtx     bool
	usedScope   bool
	scopeSeq    int
}

type fnCtx struct {
	server   bool
	body     *[]ast.Stmt
	hoisted  []ast.Stmt
	needsCtx bool
	letRefs  map[string]bool
	topNames map[string]bool
}

type motionParent struct {
	initial ast.Expr
	animate ast.Expr
}

type lexCtx struct {
	fn              *fnCtx
	scope           ast.Expr
	inCallback      bool
	parent          *motionParent
	presenceInitial ast.Expr
}

// Rewrite compiles the motion elements of prog and reports whether it changed.
func Rewrite(prog *ast.Program) bool {
	r := &rewriter{motion: map[string]bool{}, providers: map[string]string{}, created: map[string]created{}}
	for _, stmt := range prog.Body {
		imp, ok := stmt.(*ast.ImportStmt)
		if !ok || strings.Trim(imp.Source, "\"'`") != Module {
			continue
		}
		for _, n := range imp.Named {
			local := n.Local
			if local == "" {
				local = n.Remote
			}
			switch n.Remote {
			case "motion":
				r.motion[local] = true
			case "m":
				r.motion[local] = false
			default:
				if kind, ok := providerKinds[n.Remote]; ok {
					r.providers[local] = kind
				}
			}
		}
	}
	if len(r.motion) == 0 && len(r.providers) == 0 {
		return false
	}
	r.findCreated(prog)
	module := &fnCtx{letRefs: map[string]bool{}, topNames: map[string]bool{}}
	for _, stmt := range prog.Body {
		r.walkTopStmt(stmt, module)
	}
	if !r.changed {
		return false
	}
	r.finish(prog)
	return true
}

// findCreated records module-level `const X = motion.create(C)` / `motion(C)`.
func (r *rewriter) findCreated(prog *ast.Program) {
	for _, stmt := range prog.Body {
		vs := varStmtOf(stmt)
		if vs == nil {
			continue
		}
		for _, d := range vs.Decls {
			if d == nil || d.Name == "" || d.IsDestructuring {
				continue
			}
			if c, ok := r.createCall(d.Init); ok {
				r.created[d.Name] = c
			}
		}
	}
}

func varStmtOf(stmt ast.Stmt) *ast.VarStmt {
	switch s := stmt.(type) {
	case *ast.VarStmt:
		return s
	case *ast.ExportStmt:
		if vs, ok := s.Declaration.(*ast.VarStmt); ok {
			return vs
		}
	}
	return nil
}

func (r *rewriter) createCall(e ast.Expr) (created, bool) {
	call, ok := e.(*ast.CallExpr)
	if !ok || len(call.Args) < 1 {
		return created{}, false
	}
	isCreate := false
	switch c := call.Callee.(type) {
	case *ast.Identifier:
		_, isCreate = r.motion[c.Name]
	case *ast.MemberExpr:
		if id, ok := c.Object.(*ast.Identifier); ok {
			if _, m := r.motion[id.Name]; m {
				if p, ok := c.Property.(*ast.Identifier); ok && p.Name == "create" && !c.Computed {
					isCreate = true
				}
			}
		}
	}
	if !isCreate {
		return created{}, false
	}
	switch a := call.Args[0].(type) {
	case *ast.Literal:
		if a.Kind == ast.StringLit {
			return created{tag: a.Value}, true
		}
	case *ast.Identifier:
		if a.Name != "" && a.Name[0] >= 'A' && a.Name[0] <= 'Z' {
			return created{tag: a.Name, comp: a}, true
		}
	case *ast.MemberExpr:
		if name := memberName(a); name != "" {
			return created{tag: name, comp: a}, true
		}
	}
	return created{}, false
}

func memberName(e ast.Expr) string {
	switch v := e.(type) {
	case *ast.Identifier:
		return v.Name
	case *ast.MemberExpr:
		p, ok := v.Property.(*ast.Identifier)
		if !ok || v.Computed {
			return ""
		}
		head := memberName(v.Object)
		if head == "" {
			return ""
		}
		return head + "." + p.Name
	}
	return ""
}

// walkTopStmt walks a module-level statement; functions get their own
// context so providers can be created at the top of their body.
func (r *rewriter) walkTopStmt(stmt ast.Stmt, module *fnCtx) {
	switch s := stmt.(type) {
	case *ast.FnDecl:
		r.walkFunction(s.Params, &s.Body, s.Async)
		return
	case *ast.ExportStmt:
		if fn, ok := s.Declaration.(*ast.FnDecl); ok {
			r.walkFunction(fn.Params, &fn.Body, fn.Async)
			return
		}
		if vs, ok := s.Declaration.(*ast.VarStmt); ok {
			r.walkTopVar(vs, module)
			return
		}
	case *ast.VarStmt:
		r.walkTopVar(s, module)
		return
	}
	r.walk(reflect.ValueOf(stmt), lexCtx{fn: module, inCallback: true})
}

func (r *rewriter) walkTopVar(vs *ast.VarStmt, module *fnCtx) {
	for _, d := range vs.Decls {
		if d == nil {
			continue
		}
		if fn, ok := d.Init.(*ast.ArrowFn); ok && !fn.Expression {
			r.walkFunction(fn.Params, &fn.Body, fn.Async)
			continue
		}
		if fn, ok := d.Init.(*ast.ArrowFn); ok && fn.Expression && len(fn.Body) == 1 {
			// `const C = () => <motion.div/>`: turn the body into a block so
			// a provider scope can be created before the return.
			r.walkFunction(fn.Params, &fn.Body, fn.Async)
			if len(fn.Body) > 1 {
				fn.Expression = false
			}
			continue
		}
		r.walk(reflect.ValueOf(d.Init), lexCtx{fn: module, inCallback: true})
	}
}

// An async component is a server component: it has no context to read and
// no browser code, so its motion elements only render their initial state.
func (r *rewriter) walkFunction(params []*ast.Param, body *[]ast.Stmt, async bool) {
	fc := &fnCtx{body: body, letRefs: map[string]bool{}, topNames: map[string]bool{}, server: async}
	for _, p := range params {
		if p == nil {
			continue
		}
		if p.Name != "" && p.Pattern == "" {
			fc.topNames[p.Name] = true
		}
		for _, n := range patternNames(p.Target) {
			fc.topNames[n] = true
		}
	}
	for _, stmt := range *body {
		switch s := stmt.(type) {
		case *ast.VarStmt:
			for _, d := range s.Decls {
				if d == nil {
					continue
				}
				if d.Name != "" {
					fc.topNames[d.Name] = true
					if s.Kind == ast.VarLet && isEmptyInit(d.Init) {
						fc.letRefs[d.Name] = true
					}
				}
				for _, n := range d.Names {
					fc.topNames[n] = true
				}
			}
		case *ast.FnDecl:
			fc.topNames[s.Name] = true
		}
	}
	lex := lexCtx{fn: fc}
	for _, stmt := range *body {
		r.walk(reflect.ValueOf(stmt), lex)
	}
	if !fc.needsCtx && len(fc.hoisted) == 0 {
		return
	}
	var head []ast.Stmt
	if fc.needsCtx {
		r.usedCtx = true
		head = append(head, &ast.VarStmt{Kind: ast.VarConst, Decls: []*ast.VarDecl{{
			Name: ctxName,
			Init: &ast.CallExpr{Callee: &ast.MemberExpr{Object: ident(scopeCtxName), Property: ident("useContext")}},
		}}})
	}
	head = append(head, fc.hoisted...)
	stmts := *body
	// An expression-bodied arrow holds its value in a single return.
	*body = append(head, stmts...)
}

func isEmptyInit(e ast.Expr) bool {
	if e == nil {
		return true
	}
	switch v := e.(type) {
	case *ast.Identifier:
		return v.Name == "undefined"
	case *ast.Literal:
		return v.Kind == ast.NullLit
	}
	return false
}

func patternNames(e ast.Expr) []string {
	var out []string
	switch v := e.(type) {
	case *ast.Identifier:
		out = append(out, v.Name)
	case *ast.ObjectExpr:
		for _, p := range v.Properties {
			if p.Shorthand {
				out = append(out, p.Key)
				continue
			}
			out = append(out, patternNames(p.Value)...)
		}
	case *ast.ArrayExpr:
		for _, el := range v.Elements {
			out = append(out, patternNames(el)...)
		}
	case *ast.BinaryExpr:
		if v.Op == "=" {
			out = append(out, patternNames(v.Left)...)
		}
	case *ast.UnaryExpr:
		if v.Op == "..." {
			out = append(out, patternNames(v.Arg)...)
		}
	}
	return out
}

// walk descends into any AST value, handling JSX elements and noting when it
// enters a nested function (a callback: providers there are not hoisted).
func (r *rewriter) walk(v reflect.Value, lex lexCtx) {
	switch v.Kind() {
	case reflect.Interface:
		if !v.IsNil() {
			r.walk(v.Elem(), lex)
		}
	case reflect.Ptr:
		if v.IsNil() {
			return
		}
		switch n := v.Interface().(type) {
		case *ast.JSXElement:
			r.element(n, lex)
			return
		case *ast.ArrowFn:
			inner := lex
			inner.inCallback = true
			r.walk(v.Elem(), inner)
			return
		case *ast.FnDecl:
			inner := lex
			inner.inCallback = true
			r.walk(v.Elem(), inner)
			return
		}
		r.walk(v.Elem(), lex)
	case reflect.Struct:
		t := v.Type()
		for i := 0; i < v.NumField(); i++ {
			if t.Field(i).Name == "Ref" || !t.Field(i).IsExported() {
				continue
			}
			r.walk(v.Field(i), lex)
		}
	case reflect.Slice:
		for i := 0; i < v.Len(); i++ {
			r.walk(v.Index(i), lex)
		}
	}
}

func (r *rewriter) walkChildren(el *ast.JSXElement, lex lexCtx) {
	for _, c := range el.Children {
		r.walk(reflect.ValueOf(c), lex)
	}
}

func (r *rewriter) element(el *ast.JSXElement, lex lexCtx) {
	if el.Opening == nil {
		return
	}
	name := el.Opening.Name
	if kind, ok := r.providers[name]; ok {
		r.provider(el, kind, lex)
		return
	}
	if tag, comp, strict, ok := r.motionTag(name); ok {
		r.motionElement(el, tag, comp, strict, lex)
		return
	}
	for _, a := range el.Opening.Attributes {
		r.walk(reflect.ValueOf(a.Value), lex)
	}
	r.walkChildren(el, lex)
}

// motionTag resolves `motion.div`, `m.circle` and motion.create components.
func (r *rewriter) motionTag(name string) (tag string, comp ast.Expr, strict bool, ok bool) {
	if head, rest, dotted := strings.Cut(name, "."); dotted {
		s, isMotion := r.motion[head]
		if !isMotion || rest == "" || strings.Contains(rest, ".") {
			return "", nil, false, false
		}
		if rest[0] < 'a' || rest[0] > 'z' {
			return "", nil, false, false
		}
		return rest, nil, s, true
	}
	if c, isCreated := r.created[name]; isCreated {
		return c.tag, c.comp, false, true
	}
	return "", nil, false, false
}

func ident(name string) *ast.Identifier { return &ast.Identifier{Name: name} }

// clone deep-copies an expression that is written in a second place: later
// passes rewrite expressions in place (auto-calling a hook result, renaming
// bindings), and a node shared by two places would be rewritten twice.
func clone(e ast.Expr) ast.Expr {
	if e == nil {
		return nil
	}
	return cloneValue(reflect.ValueOf(e)).Interface().(ast.Expr)
}

func cloneValue(v reflect.Value) reflect.Value {
	switch v.Kind() {
	case reflect.Interface:
		if v.IsNil() {
			return v
		}
		out := reflect.New(v.Type()).Elem()
		out.Set(cloneValue(v.Elem()))
		return out
	case reflect.Pointer:
		if v.IsNil() {
			return v
		}
		out := reflect.New(v.Type().Elem())
		out.Elem().Set(cloneValue(v.Elem()))
		return out
	case reflect.Slice:
		if v.IsNil() {
			return v
		}
		out := reflect.MakeSlice(v.Type(), v.Len(), v.Len())
		for i := 0; i < v.Len(); i++ {
			out.Index(i).Set(cloneValue(v.Index(i)))
		}
		return out
	case reflect.Struct:
		out := reflect.New(v.Type()).Elem()
		out.Set(v)
		for i := 0; i < v.NumField(); i++ {
			if f := out.Field(i); f.CanSet() && v.Type().Field(i).Name != "Ref" {
				f.Set(cloneValue(v.Field(i)))
			}
		}
		return out
	}
	return v
}

func strLit(s string) *ast.Literal { return &ast.Literal{Kind: ast.StringLit, Value: s} }

func undefinedExpr() ast.Expr { return ident("undefined") }

func getter(e ast.Expr) *ast.ArrowFn {
	return &ast.ArrowFn{Expression: true, Body: []ast.Stmt{&ast.ReturnStmt{Value: e}}}
}

func attrValue(a *ast.JSXAttr) ast.Expr {
	if a.Value == nil {
		return &ast.Literal{Kind: ast.BoolLit, Value: "true"}
	}
	return a.Value
}

const (
	ctxName      = "__kmCtx"
	scopeCtxName = "__KmScope"
	refName      = "__kmRef"
	scopeName    = "__kmScope"
	dragName     = "__kmDrag"
	layoutName   = "__kmLayout"
	gestureName  = "__kmGestures"
	untrackName  = "untrack"
)

// scopeExpr is the scope an element or provider gets: the innermost provider
// of this module around it, or the component's context.
func (r *rewriter) scopeExpr(lex lexCtx) ast.Expr {
	if lex.scope != nil {
		return lex.scope
	}
	if lex.fn == nil || lex.fn.body == nil || lex.fn.server {
		return undefinedExpr()
	}
	lex.fn.needsCtx = true
	return ident(ctxName)
}

// hoistable reports whether every name expr reads is declared where the
// component body starts (or at module level), so it can be read from there.
func hoistable(lex lexCtx, exprs []ast.Expr) bool {
	if lex.inCallback || lex.fn == nil || lex.fn.body == nil || lex.fn.server {
		return false
	}
	ok := true
	for _, e := range exprs {
		visitIdents(reflect.ValueOf(e), func(name string) {
			if lex.fn.topNames[name] {
				return
			}
			// Bindings declared inside the function below its top level
			// (blocks, callbacks) are not visible at its start.
			if lex.fn.blockNames()[name] {
				ok = false
			}
		})
	}
	return ok
}

func (f *fnCtx) blockNames() map[string]bool {
	out := map[string]bool{}
	if f.body == nil {
		return out
	}
	for _, stmt := range *f.body {
		if _, top := stmt.(*ast.VarStmt); top {
			continue
		}
		visitDecls(reflect.ValueOf(stmt), func(name string) {
			if !f.topNames[name] {
				out[name] = true
			}
		})
	}
	return out
}

func visitIdents(v reflect.Value, fn func(string)) {
	switch v.Kind() {
	case reflect.Interface:
		if !v.IsNil() {
			visitIdents(v.Elem(), fn)
		}
	case reflect.Ptr:
		if v.IsNil() {
			return
		}
		if id, ok := v.Interface().(*ast.Identifier); ok {
			fn(id.Name)
			return
		}
		visitIdents(v.Elem(), fn)
	case reflect.Struct:
		t := v.Type()
		for i := 0; i < v.NumField(); i++ {
			if t.Field(i).Name == "Ref" || !t.Field(i).IsExported() {
				continue
			}
			visitIdents(v.Field(i), fn)
		}
	case reflect.Slice:
		for i := 0; i < v.Len(); i++ {
			visitIdents(v.Index(i), fn)
		}
	}
}

func visitDecls(v reflect.Value, fn func(string)) {
	switch v.Kind() {
	case reflect.Interface:
		if !v.IsNil() {
			visitDecls(v.Elem(), fn)
		}
	case reflect.Ptr:
		if v.IsNil() {
			return
		}
		switch n := v.Interface().(type) {
		case *ast.VarDecl:
			if n.Name != "" {
				fn(n.Name)
			}
			for _, name := range n.Names {
				fn(name)
			}
		case *ast.Param:
			if n.Name != "" {
				fn(n.Name)
			}
			for _, name := range patternNames(n.Target) {
				fn(name)
			}
		}
		visitDecls(v.Elem(), fn)
	case reflect.Struct:
		t := v.Type()
		for i := 0; i < v.NumField(); i++ {
			if t.Field(i).Name == "Ref" || !t.Field(i).IsExported() {
				continue
			}
			visitDecls(v.Field(i), fn)
		}
	case reflect.Slice:
		for i := 0; i < v.Len(); i++ {
			visitDecls(v.Index(i), fn)
		}
	}
}

func propsObject(attrs []*ast.JSXAttr, skip func(string) bool) *ast.ObjectExpr {
	obj := &ast.ObjectExpr{}
	for _, a := range attrs {
		if a.Spread {
			obj.Properties = append(obj.Properties, &ast.ObjectProp{Spread: true, Value: clone(a.Value)})
			continue
		}
		if skip != nil && skip(a.Name) {
			continue
		}
		obj.Properties = append(obj.Properties, &ast.ObjectProp{Key: a.Name, Value: clone(attrValue(a)), KeyQuoted: !isIdentName(a.Name)})
	}
	return obj
}

func isIdentName(s string) bool {
	if s == "" {
		return false
	}
	for i, c := range s {
		if c == '_' || c == '$' || (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || (i > 0 && c >= '0' && c <= '9') {
			continue
		}
		return false
	}
	return true
}

func (r *rewriter) provider(el *ast.JSXElement, kind string, lex lexCtx) {
	attrs := el.Opening.Attributes
	var exprs []ast.Expr
	var initial ast.Expr
	for _, a := range attrs {
		if a.Name == "__kmScope" {
			return
		}
		exprs = append(exprs, a.Value)
		if a.Name == "initial" && !a.Spread {
			initial = attrValue(a)
		}
	}
	for _, a := range attrs {
		r.walk(reflect.ValueOf(a.Value), lex)
	}
	inner := lex
	if kind == "presence" && initial != nil {
		inner.presenceInitial = initial
	}
	if hoistable(lex, exprs) {
		r.scopeSeq++
		name := "__kmS" + strconv.Itoa(r.scopeSeq)
		parentScope := r.scopeExpr(lex)
		call := &ast.CallExpr{Callee: ident(scopeName), Args: []ast.Expr{
			strLit(kind),
			getter(propsObject(attrs, func(n string) bool { return n == "children" || n == "key" })),
			parentScope,
		}}
		lex.fn.hoisted = append(lex.fn.hoisted, &ast.VarStmt{Kind: ast.VarConst, Decls: []*ast.VarDecl{{Name: name, Init: call}}})
		el.Opening.Attributes = append(el.Opening.Attributes, &ast.JSXAttr{Position: el.Position, Name: "__kmScope", Value: ident(name)})
		inner.scope = ident(name)
		r.usedScope = true
		r.changed = true
	}
	r.walkChildren(el, inner)
}

func (r *rewriter) motionElement(el *ast.JSXElement, tag string, comp ast.Expr, strict bool, lex lexCtx) {
	r.changed = true
	attrs := el.Opening.Attributes
	var dom []*ast.JSXAttr
	motionProps := &ast.ObjectExpr{}
	var styleExpr, refExpr ast.Expr
	values := map[string]ast.Expr{}
	drag, layout, gesture := false, false, false
	for _, a := range attrs {
		if a.Spread {
			dom = append(dom, &ast.JSXAttr{Position: a.Position, Spread: true, Value: &ast.CallExpr{Callee: ident("__kmDom"), Args: []ast.Expr{clone(a.Value)}}})
			motionProps.Properties = append(motionProps.Properties, &ast.ObjectProp{Spread: true, Value: a.Value})
			continue
		}
		switch {
		case a.Name == "ref":
			refExpr = a.Value
			continue
		case a.Name == "style":
			styleExpr = a.Value
		case !IsMotionProp(a.Name):
			dom = append(dom, a)
			continue
		}
		v := attrValue(a)
		values[a.Name] = v
		motionProps.Properties = append(motionProps.Properties, &ast.ObjectProp{Key: a.Name, Value: v})
		if strings.HasPrefix(a.Name, "drag") || strings.HasPrefix(a.Name, "onPan") || a.Name == "_dragX" || a.Name == "_dragY" {
			drag = true
		}
		if a.Name == "layout" || a.Name == "layoutId" {
			layout = true
		}
		if isGestureProp(a.Name) {
			gesture = true
		}
	}
	for _, p := range motionProps.Properties {
		r.walk(reflect.ValueOf(p.Value), lex)
	}
	for _, a := range dom {
		r.walk(reflect.ValueOf(a.Value), lex)
	}
	scope := r.scopeExpr(lex)
	val := func(name string) ast.Expr {
		if v, ok := values[name]; ok {
			return clone(v)
		}
		return undefinedExpr()
	}
	var inherited, inheritedAnimate ast.Expr = undefinedExpr(), undefinedExpr()
	if lex.parent != nil {
		if lex.parent.initial != nil {
			inherited = clone(lex.parent.initial)
		}
		if lex.parent.animate != nil {
			inheritedAnimate = clone(lex.parent.animate)
		}
	}
	presenceInitial := clone(lex.presenceInitial)
	if presenceInitial == nil {
		presenceInitial = undefinedExpr()
	}
	target := &ast.CallExpr{Callee: ident("__kmTarget"), Args: []ast.Expr{
		val("initial"), val("animate"), val("variants"), val("custom"), inherited, inheritedAnimate, presenceInitial, val("inherit"),
	}}
	svg := comp == nil && isSVGTag(tag)
	if styleExpr == nil {
		styleExpr = undefinedExpr()
	} else {
		styleExpr = clone(styleExpr)
	}
	styleCall := &ast.CallExpr{Callee: ident(untrackName), Args: []ast.Expr{getter(&ast.CallExpr{
		Callee: ident("__kmStyle"),
		Args:   []ast.Expr{styleExpr, target, &ast.Literal{Kind: ast.BoolLit, Value: strconv.FormatBool(svg)}},
	})}}
	refArgs := []ast.Expr{getter(motionProps), r.userRef(refExpr, lex), scope, strLit(tag)}
	var features []ast.Expr
	if layout {
		features = append(features, ident(layoutName))
		r.usedLayout = true
	}
	if drag {
		features = append(features, ident(dragName))
		r.usedDrag = true
	}
	if gesture {
		features = append(features, ident(gestureName))
		r.usedGesture = true
	}
	if len(features) > 0 || strict {
		refArgs = append(refArgs, &ast.ArrayExpr{Elements: features})
	}
	if strict {
		refArgs = append(refArgs, &ast.Literal{Kind: ast.BoolLit, Value: "true"})
	}
	out := append(dom, &ast.JSXAttr{Position: el.Position, Name: "ref", Value: &ast.CallExpr{Callee: ident(refName), Args: refArgs}})
	out = append(out, &ast.JSXAttr{Position: el.Position, Name: "style", Value: styleCall})
	if svg {
		attrsTarget := clone(target)
		out = append(out, &ast.JSXAttr{Position: el.Position, Spread: true, Value: &ast.CallExpr{Callee: ident(untrackName), Args: []ast.Expr{getter(&ast.CallExpr{
			Callee: ident("__kmAttrs"),
			Args:   []ast.Expr{attrsTarget, &ast.Literal{Kind: ast.BoolLit, Value: strconv.FormatBool(tag == "svg")}},
		})}}})
	}
	el.Opening.Attributes = out
	name := tag
	if comp != nil {
		name = memberName(comp)
	}
	el.Opening.Name = name
	if el.Closing != nil {
		el.Closing.Name = name
	}
	inner := lex
	inner.parent = &motionParent{initial: values["initial"], animate: values["animate"]}
	if inner.parent.initial == nil && lex.parent != nil {
		inner.parent.initial = lex.parent.initial
	}
	if inner.parent.animate == nil && lex.parent != nil {
		inner.parent.animate = lex.parent.animate
	}
	r.walkChildren(el, inner)
}

// userRef is the element's own ref. A Krate variable ref (`let el;
// <div ref={el}>`) is assigned through a callback.
func (r *rewriter) userRef(e ast.Expr, lex lexCtx) ast.Expr {
	if e == nil {
		return undefinedExpr()
	}
	if id, ok := e.(*ast.Identifier); ok && lex.fn != nil && lex.fn.letRefs[id.Name] {
		return &ast.ArrowFn{
			Params: []*ast.Param{{Name: "__kmEl"}},
			Body:   []ast.Stmt{&ast.ExprStmt{Expression: &ast.BinaryExpr{Left: ident(id.Name), Op: "=", Right: ident("__kmEl")}}},
		}
	}
	return e
}

// finish adds the imports and helpers the rewritten elements use and drops
// the motion bindings nothing reads anymore.
func (r *rewriter) finish(prog *ast.Program) {
	var imports []ast.Stmt
	engine := []ast.NamedImport{{Local: refName, Remote: refName}}
	if r.usedScope {
		engine = append(engine, ast.NamedImport{Local: scopeName, Remote: scopeName})
	}
	imports = append(imports, &ast.ImportStmt{Source: `"` + EngineModule + `"`, Named: engine})
	if r.usedDrag {
		imports = append(imports, &ast.ImportStmt{Source: `"` + DragModule + `"`, Named: []ast.NamedImport{{Local: dragName, Remote: "dragFeatures"}}})
	}
	if r.usedLayout {
		imports = append(imports, &ast.ImportStmt{Source: `"` + LayoutModule + `"`, Named: []ast.NamedImport{{Local: layoutName, Remote: "layoutFeatures"}}})
	}
	if r.usedGesture {
		imports = append(imports, &ast.ImportStmt{Source: `"` + GestureMod + `"`, Named: []ast.NamedImport{{Local: gestureName, Remote: "gestureFeatures"}}})
	}
	if !importsName(prog, RuntimeMod, untrackName) {
		imports = append(imports, &ast.ImportStmt{Source: `"` + RuntimeMod + `"`, Named: []ast.NamedImport{{Local: untrackName, Remote: untrackName}}})
	}
	if r.usedCtx {
		imports = append(imports, &ast.ImportStmt{Source: `"` + Module + `"`, Named: []ast.NamedImport{{Local: scopeCtxName, Remote: "MotionScope"}}})
	}
	helpers := parseHelpers()
	body := make([]ast.Stmt, 0, len(prog.Body)+len(imports)+len(helpers))
	body = append(body, imports...)
	body = append(body, prog.Body...)
	body = append(body, helpers...)
	prog.Body = body
	r.dropUnused(prog)
}

func importsName(prog *ast.Program, source, name string) bool {
	for _, stmt := range prog.Body {
		imp, ok := stmt.(*ast.ImportStmt)
		if !ok || strings.Trim(imp.Source, "\"'`") != source {
			continue
		}
		for _, n := range imp.Named {
			if n.Remote == name && (n.Local == "" || n.Local == name) {
				return true
			}
		}
	}
	return false
}

// dropUnused removes motion/m import specifiers and motion.create
// declarations that no code references after the rewrite.
func (r *rewriter) dropUnused(prog *ast.Program) {
	counts := map[string]int{}
	visitIdentsCounting(reflect.ValueOf(prog), counts)
	kept := prog.Body[:0]
	for _, stmt := range prog.Body {
		if vs := varStmtOf(stmt); vs != nil {
			decls := vs.Decls[:0]
			for _, d := range vs.Decls {
				if d != nil && d.Name != "" {
					if _, isCreated := r.created[d.Name]; isCreated && counts[d.Name] == 0 {
						continue
					}
				}
				decls = append(decls, d)
			}
			vs.Decls = decls
			if len(decls) == 0 {
				if _, exported := stmt.(*ast.ExportStmt); !exported {
					continue
				}
			}
		}
		kept = append(kept, stmt)
	}
	prog.Body = kept
	counts = map[string]int{}
	visitIdentsCounting(reflect.ValueOf(prog), counts)
	for _, stmt := range prog.Body {
		imp, ok := stmt.(*ast.ImportStmt)
		if !ok || strings.Trim(imp.Source, "\"'`") != Module {
			continue
		}
		named := imp.Named[:0]
		for _, n := range imp.Named {
			local := n.Local
			if local == "" {
				local = n.Remote
			}
			if _, isMotion := r.motion[local]; isMotion && counts[local] == 0 {
				continue
			}
			named = append(named, n)
		}
		imp.Named = named
	}
	kept = prog.Body[:0]
	for _, stmt := range prog.Body {
		if imp, ok := stmt.(*ast.ImportStmt); ok && strings.Trim(imp.Source, "\"'`") == Module && len(imp.Named) == 0 && imp.Default == "" && imp.Namespace == "" {
			continue
		}
		kept = append(kept, stmt)
	}
	prog.Body = kept
}

func visitIdentsCounting(v reflect.Value, counts map[string]int) {
	switch v.Kind() {
	case reflect.Interface:
		if !v.IsNil() {
			visitIdentsCounting(v.Elem(), counts)
		}
	case reflect.Ptr:
		if v.IsNil() {
			return
		}
		switch n := v.Interface().(type) {
		case *ast.Identifier:
			counts[n.Name]++
			return
		case *ast.JSXElement:
			if n.Opening != nil {
				head, _, _ := strings.Cut(n.Opening.Name, ".")
				counts[head]++
			}
		case *ast.ImportStmt:
			return
		}
		visitIdentsCounting(v.Elem(), counts)
	case reflect.Struct:
		t := v.Type()
		for i := 0; i < v.NumField(); i++ {
			if t.Field(i).Name == "Ref" || !t.Field(i).IsExported() {
				continue
			}
			visitIdentsCounting(v.Field(i), counts)
		}
	case reflect.Slice:
		for i := 0; i < v.Len(); i++ {
			visitIdentsCounting(v.Index(i), counts)
		}
	}
}

func parseHelpers() []ast.Stmt {
	p := parser.New(lexer.ForFile("krate-motion-helpers.js", helperSource).Tokenize())
	p.Filename = "krate-motion-helpers.js"
	p.SetSource(helperSource)
	prog := p.ParseProgram()
	return prog.Body
}
