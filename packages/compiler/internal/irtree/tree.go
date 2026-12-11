package irtree

import (
	"fmt"
	"strings"

	"github.com/kratejs/krate/packages/compiler/ast"
	"github.com/kratejs/krate/packages/compiler/internal/diag"
	"github.com/kratejs/krate/packages/compiler/internal/jsvalue"
)

// SlotID
// SlotID is a stable, deterministic identifier for every dynamic region
// in the component tree. Built from tree path + optional data key.
type SlotID string

// joinSlotID concatenates parent and child with a dot separator.
func joinSlotID(parent, child string) SlotID {
	if parent == "" {
		return SlotID(child)
	}
	return SlotID(parent + "." + child)
}

// joinSlotIDKey appends a key suffix with a colon separator.
func joinSlotIDKey(parent SlotID, key string) SlotID {
	return SlotID(string(parent) + ":" + key)
}

// ComponentTier
type ComponentTier int

const (
	TierUnknown ComponentTier = iota
	TierStatic                // @static directive, *.static.tsx
	TierServer                // @server directive, *.server.tsx, config list
	TierRuntime               // @runtime directive, *.runtime.tsx, config list
	TierClient                // default: signals/handlers need hydration
)

// String returns the tier name for debugging.
func (t ComponentTier) String() string {
	switch t {
	case TierStatic:
		return "static"
	case TierServer:
		return "server"
	case TierRuntime:
		return "runtime"
	case TierClient:
		return "client"
	default:
		return "unknown"
	}
}

// Annotations
// Annotations holds static analysis results for a program.
// Defined here to avoid import cycles between annotator and irtree.
type Annotations struct {
	ComponentTiers map[string]ComponentTier
	SourceFile     string
	HasStreaming   bool
	HasSuspense    bool
	EntryPoint     string
	Signals        map[string]ast.Expr
	UsedComponents map[string]bool
	Functions      map[string]*ast.FnDecl
	// ComponentSources maps each used function name to the source file it was
	// defined in, so tier classification uses the component's OWN file (e.g.
	// *.runtime.tsx convention) instead of the page's directive.
	ComponentSources map[string]string
	// ComponentRaw maps each used function name to the raw source text of the
	// module it was defined in, for directive detection per module.
	ComponentRaw map[string]string
	// UseClient marks the used components defined in a module that starts
	// with "use client". They always take the client path, so what the build
	// cannot evaluate is filled in by the browser (see componentNeedsClient).
	UseClient map[string]bool
	// CVAFactories maps a module-level `const X = cva(base, config)` binding to
	// its resolved spec, across the entry and all imported modules. Used to fold
	// shadcn/ui variant calls to static class strings.
	CVAFactories map[string]*CVASpec
	// ContextDefaults maps a module-level `const X = createContext(v)` binding to
	// the literal default v, so `X.useContext()` folds during SSR.
	ContextDefaults map[string]jsvalue.Value
	// ClassComponents records class declarations that extend Component/
	// PureComponent, so the builder can emit a specific diagnostic (class
	// component lowering is not implemented yet).
	ClassComponents map[string]bool
	// ClassRejections holds, per class component that could not be lowered, a
	// warning positioned at the unsupported member (shouldComponentUpdate, a
	// static or private member, an unknown this.x read, ...). The builder
	// reports it when the component is used.
	ClassRejections map[string]diag.Diagnostic
	// DecoratedClasses holds, per top-level class that carries decorators
	// (lowered by esbuild into a reassignment of the class binding), the
	// warning reported where the class is used as a component.
	DecoratedClasses map[string]diag.Diagnostic
	// UnresolvedHOCs holds, per `const Name = withX(...)` binding that looks
	// like a higher-order component application but could not be turned into
	// a component function, why. Rendering one fails the build: it would
	// otherwise render nothing.
	UnresolvedHOCs map[string]diag.Diagnostic
	// LazyComponents maps a component binding declared with React.lazy() to
	// its declaration. Its hydration code goes into a separate chunk.
	LazyComponents map[string]LazyComponent
	// ClassBoundaries names the lowered class components that are error
	// boundaries (static getDerivedStateFromError and/or componentDidCatch).
	ClassBoundaries map[string]bool
	// ClassNotes holds non-blocking warnings for lowered class components
	// (for example a boundary without getDerivedStateFromError), reported once
	// when the component is rendered.
	ClassNotes map[string][]diag.Diagnostic
}

// IsLoweredClass reports whether name is a React class component that was
// lowered to a function component.
func (a *Annotations) IsLoweredClass(name string) bool {
	if a == nil || !a.ClassComponents[name] {
		return false
	}
	_, rejected := a.ClassRejections[name]
	return !rejected
}

// (Annotations continues below.)

// SlotNode interface
// Every child of a ComponentNode implements this interface. The emitter
// type-switches on the concrete type to produce HTML + metadata.
type SlotNode interface {
	slotNode()
	GetID() SlotID
}

// StaticHTML - pure HTML, no dynamic behavior
type StaticHTML struct {
	HTML string
}

func (s *StaticHTML) slotNode()     {}
func (s *StaticHTML) GetID() SlotID { return "" }

// GoComponentRef identifies an imported Go component (a `<Card>` where Card comes
// from `./card.go`).
type GoComponentRef struct {
	File string        // absolute path of the component's .go file
	Func string        // exported Go function name
	Tier ComponentTier // TierServer (build-time) or TierRuntime (per request)
}

// GoComponentSlot renders an imported Go component. Server-tier slots are
// rendered at build time by the Go host (batch); runtime-tier slots become
// request-time regions.
type GoComponentSlot struct {
	ID       SlotID
	Ref      GoComponentRef
	Props    map[string]string // attr name -> JSON-encoded value ("" for children)
	Children []SlotNode
	Pos      ast.Pos // JSX tag-name position at the call site (for SSR baking)
}

func (s *GoComponentSlot) slotNode()     {}
func (s *GoComponentSlot) GetID() SlotID { return s.ID }

// TextSlot - simple signal read: {count()}
type TextSlot struct {
	ID      SlotID
	Signal  SignalDecl
	Initial string
}

func (s *TextSlot) slotNode()     {}
func (s *TextSlot) GetID() SlotID { return s.ID }

// ExprSlot - complex expression: {x() > 0 ? "yes" : "no"}
type ExprSlot struct {
	ID         SlotID
	ExprSource string
	Initial    string
	// InitialHTML is the SSR markup of a value that holds JSX (a derived
	// `const badge = on ? <b/> : <i/>`); it is trusted, already-escaped
	// output of the build-time renderer and replaces Initial.
	InitialHTML string
	// PropJSX is the call-site JSX a `{props.X}` child reads. The emitter
	// renders it for the server when it can; hydration still fills the slot.
	PropJSX ast.Expr
	// PropScope holds the caller's values PropJSX reads.
	PropScope map[string]jsvalue.Value
	// PropSlots are the client components inside PropJSX, built in the
	// caller's scope, so the server markup holds their initial state.
	PropSlots []SlotNode
	Signals   []string
	// File and Pos locate the expression in its source (hydration source maps).
	File string
	Pos  ast.Pos
	// Unresolved is set when the build could not compute the value, so Initial
	// is empty only because it is unknown.
	Unresolved bool
	// Volatile is set when the value reads no signal and is known only
	// through the build clock or Math.random: final in a component that
	// ships no code, recomputed on load in one that hydrates.
	Volatile bool
}

func (s *ExprSlot) slotNode()     {}
func (s *ExprSlot) GetID() SlotID { return s.ID }

// ConditionalSlot - ternary with JSX in branches
// Both branches are statically rendered (render-both) wrapped in togglable
// wrapper elements. Hydration toggles their visibility based on the test.
type ConditionalSlot struct {
	ID            SlotID
	ExprSource    string // full ternary JS (unused at hydration; kept for compat)
	TestJS        string // JS expression for the ternary test (used to toggle)
	Initial       string
	InitialActive bool // whether the consequent branch is active initially
	// SVG marks a conditional inside an <svg>: its hoisted template is
	// parsed in the SVG namespace (wrapped in an <svg> element).
	SVG        bool
	Consequent []SlotNode
	Alternate  []SlotNode
	Signals    []string
	// Activity marks a React <Activity>: the Consequent is always in the page
	// (inside a wrapper element) and TestJS only shows or hides it, keeping
	// state while hidden.
	Activity bool
}

func (s *ConditionalSlot) slotNode()     {}
func (s *ConditionalSlot) GetID() SlotID { return s.ID }

// ListSlot - .map() rendering
type ListSlot struct {
	ID         SlotID
	ExprSource string
	Items      []*ListItem
	// Keyed reports that the map callback returns keyed JSX: rows are matched
	// by key on update instead of by index.
	Keyed   bool
	Signals []string
	// Bind is the runtime list binding (see keyed.go); nil keeps the
	// whole-region re-render of ExprSource.
	Bind *ListBinding
	// Components lists the client component names referenced by the list's
	// map body JSX (e.g. <Toast> in toasts().map(t => <Toast/>)). These must
	// be emitted into the hydration scope so the runtime `h()` call can invoke
	// the component function when re-rendering the list.
	Components []string
}

func (s *ListSlot) slotNode()     {}
func (s *ListSlot) GetID() SlotID { return s.ID }

// ListBinding is the hydration form of a list slot: krateBindList(slot,
// () => Source, Key, Render, accessor ? 1 : 0).
type ListBinding struct {
	Source   string
	Key      string
	Render   string
	Accessor bool
}

// ListItem represents a single item in a ListSlot. Key is the item's marker
// key: "$" plus the folded key prop for keyed rows, or the index.
type ListItem struct {
	Key      string
	Contents []SlotNode
	Data     map[string]string
}

// ComponentSlot - embedded child component instance
type ComponentSlot struct {
	ID        SlotID
	Component *ComponentNode
	// Tag is the JSX tag the slot was built from. It differs from the
	// component's name when the tag is an import alias (`<KDialog>` for
	// `import { Dialog as KDialog }`) or a member of one.
	Tag string
}

// SlotTag is the tag a build-time evaluator meets for the slot.
func (s *ComponentSlot) SlotTag() string {
	if s.Tag != "" {
		return s.Tag
	}
	if s.Component != nil {
		return s.Component.Name
	}
	return ""
}

func (s *ComponentSlot) slotNode()     {}
func (s *ComponentSlot) GetID() SlotID { return s.ID }

// SuspenseMode - how a Suspense boundary is emitted
type SuspenseMode int

const (
	// SuspenseModeDefault falls back to baking the fallback inside markers.
	SuspenseModeDefault SuspenseMode = iota
	// SuspenseModeStatic bakes the resolved (primary) content inside markers
	// because everything in the boundary is statically renderable at build time.
	SuspenseModeStatic
	// SuspenseModeRegion bakes the fallback inside markers and defers the
	// primary to a per-region request-time render (runtime/server components
	// or props driven by params/query). Go splices the region result in place.
	SuspenseModeRegion
)

func (m SuspenseMode) String() string {
	switch m {
	case SuspenseModeStatic:
		return "static"
	case SuspenseModeRegion:
		return "region"
	default:
		return "default"
	}
}

// SuspenseSlot - streaming boundary
type SuspenseSlot struct {
	ID       SlotID
	Fallback []SlotNode
	Resolved []SlotNode
	Primary  *ComponentNode
	StreamID string
	Mode     SuspenseMode
}

func (s *SuspenseSlot) slotNode()     {}
func (s *SuspenseSlot) GetID() SlotID { return s.ID }

// MetaSlot - Head/Script/Style content routed to page metadata
type MetaSlot struct {
	ComponentName string
	Children      []SlotNode
}

func (s *MetaSlot) slotNode()     {}
func (s *MetaSlot) GetID() SlotID { return "" }

// ChildrenSlot - placeholder for {children} in layouts
type ChildrenSlot struct {
	Content string // filled by injectChildrenHTML at emit time
}

func (s *ChildrenSlot) slotNode()     {}
func (s *ChildrenSlot) GetID() SlotID { return "" }

// AttrBinding - dynamic attribute: <div class={expr()}>
type AttrBinding struct {
	ElementSlotID SlotID
	// InLists names the list slots whose rows contain the element (see
	// ComponentSignature.InLists).
	InLists     []SlotID
	AttrName    string
	SignalName  string
	ExprSource  string
	Initial     string
	InitialExpr ast.Expr
	IsString    bool
	// Prop is the JSX prop name (defaultValue, defaultChecked, ...) when it
	// differs from AttrName, so form-control defaults bind the right property.
	Prop string
	// HydrateOnly marks a binding whose attribute is already rendered
	// statically (a constant controlled value); only the hydration call is
	// emitted.
	HydrateOnly bool
	// Guard is a JS condition the binding's expression may run under. An
	// element inside a conditional's branch is bound while that branch is
	// hidden (it sits in a template), and `user.url` under `{user && <a/>}`
	// must not be evaluated while user is null. Empty means always.
	Guard string
}

// HandlerDecl - event handler: onClick={() => fn()}
type HandlerDecl struct {
	ElementSlotID SlotID
	// InLists names the list slots whose rows contain the element (see
	// ComponentSignature.InLists).
	InLists []SlotID
	// Prop is the React prop name (onClick, onChangeCapture); the runtime maps
	// it to native events, phases and delegation.
	Prop    string
	Event   string
	Body    string
	Signals []string
	// Capture attaches a capture-phase listener (onClickCapture). Direct
	// attaches a listener on the element itself (capture handlers and
	// non-bubbling events), bypassing the delegated bubble-phase listener.
	Capture bool
	Direct  bool
	// File and Pos locate the handler expression in its original source, for
	// hydration source maps.
	File string
	Pos  ast.Pos
	// local names the component-body function the handler is (onClick=
	// {handleCopy}); finishClientComponent binds that declaration instead of
	// a second copy of its body when the scope declares it.
	local string
}

// RefBinding - ref={someVar} on an element
// RefBinding captures an element's `ref` attribute so the hydration bundle can
// assign the live DOM node to the referenced variable after the page loads.
// Target is the JS variable expression to assign (e.g. "wrapRef").
type RefBinding struct {
	ElementSlotID SlotID
	// InLists names the list slots whose rows contain the element (see
	// ComponentSignature.InLists).
	InLists []SlotID
	// Target is the assignment target for object refs (`ref={myRef}` ->
	// `myRef.current = el` or `myRef = el`). Mutually exclusive with Callback.
	Target string
	// Callback holds the full JS for callback refs (`ref={(el) => {...}}`).
	// When set, the callback receives the mounted element directly and no
	// assignment wrapper is generated. Mutually exclusive with Target.
	Callback string
	// Adaptive marks an identifier ref whose runtime value may be either a
	// `{current}` ref object or a callback (e.g. a ref forwarded through props
	// or params). The emitted setter invokes it as a function or assigns
	// `.current` accordingly.
	Adaptive bool
}

// SignalDecl - per-instance signal declaration
type SignalDecl struct {
	Name        string
	SetterName  string
	Initial     string
	IsString    bool
	InitialExpr ast.Expr
	// RawInit is a JS expression source to emit as the signal's initial value
	// when the initializer is non-constant (e.g. createSignal(Math.random())).
	// When non-empty it takes precedence over Initial/IsString so the client
	// evaluates the real expression instead of a dropped/undefined value.
	RawInit string
	// FactoryJS is a complete JS factory call (`createReducer(..., ...)`) emitted
	// verbatim in place of `createSignal(...)`. Used for reactive primitives
	// whose setter is not a plain createSignal write (e.g. createReducer's
	// reducer dispatch). Empty for ordinary signals.
	FactoryJS string
	// OptionsJS is the second-argument source for `createSignal(value, options)`
	// (e.g. `{ persist: 'key' }`), emitted verbatim so runtime persistence
	// survives hydration. Empty when the signal has no options.
	OptionsJS string
}

// ComponentNode - a single component instance in the tree
// BodyPos is where a statement of a hydration scope is in the source.
type BodyPos struct {
	File string
	Line int
	Col  int
}

type ComponentNode struct {
	// BodyPos maps the generated JS of the hydration body statements
	// (ExtraVars, PreSignalVars, Effects) to their source positions; only
	// with BuildOptions.SourcePositions.
	BodyPos map[string]BodyPos
	ID      SlotID
	Name    string
	Tier    ComponentTier
	Fn      *ast.FnDecl
	// Lazy marks an instance of a React.lazy() component (see LazyComponent).
	// LazyLoader is set when its loader is not a static import.
	Lazy       bool
	LazyLoader string
	// StateHooks marks a component that calls a project function creating
	// reactive state (see hookstate.go); it always hydrates.
	StateHooks bool
	Props      map[string]ast.Expr
	// RuntimeProps holds resolved prop values for runtime-tier components
	// (prop name -> value). These are serialized into the page's runtime props
	// script so the serve-time renderer can pass them to the component.
	RuntimeProps map[string]any
	// ServerComponent marks a runtime-tier node whose component is an async
	// function (a server component). Its region renders from the page server
	// bundle instead of a standalone runtime component bundle.
	ServerComponent bool
	// Runtime selects the region render engine for a runtime-tier node: "" (Node
	// SSR sidecar) or "go" (Go host, rendered via /__krate/gorender).
	Runtime string

	Signals      []SignalDecl
	AttrBindings []AttrBinding
	Handlers     []HandlerDecl
	RefBindings  []RefBinding
	Effects      []string
	Memos        []string
	ExtraVars    []string
	// PropsRegs holds the structured form of the child props registrations
	// in ExtraVars, so the renderer can emit only the props each child's
	// client code reads (see renderer/propsreads.go). A registration missing
	// here is emitted as-is.
	PropsRegs []PropsReg
	// PureDecls maps the ExtraVars and PreSignalVars entries that declare one
	// name without side effects (function declarations, locals folded to a
	// build-time literal) to that name. The renderer leaves out one that no
	// other code in the scope references.
	PureDecls map[string]string
	// FuncProps records the call-site props whose values are function
	// references (a local function or arrow in the parent scope) rather than
	// const-foldable values. Such props cannot be serialized to a literal: the
	// child must read them from the __krate_props registry at runtime, and any
	// `var X = props.<funcProp>` local must be emitted as a live read of
	// props.<funcProp> instead of being const-folded to the function's name.
	// IslandBoot holds page-scope registration statements for external islands
	// whose props come from this component's signals. They run inside the
	// component IIFE so signal getters and setters are in scope.
	IslandBoot []string
	FuncProps  map[string]bool
	// FuncPropAliases holds `var <local>=props.<funcProp>` declarations for
	// locals that alias a function prop. They must be emitted after the
	// `var props=__krate_props[...]` binding but before any effects/handlers
	// that invoke the aliased function.
	FuncPropAliases []string
	// PreSignalVars holds local variable declarations that must be emitted
	// BEFORE signal initializers. Signal RawInits like createSignal(initial.x)
	// evaluate local values at hydration time, so any local var they reference
	// has to be declared first (JS hoists `var` names to undefined, not values).
	PreSignalVars []string
	// BodyUses lists every signal read or written anywhere in the component's
	// function body (including named functions and control flow), so the
	// reactive validator knows these signals are used even when they don't
	// appear in a binding/handler/effect signature.
	BodyUses []string

	Children []SlotNode

	InstanceID string
	SourceFile string
	// Module is the module that defines the component function ("" when
	// unknown).
	Module string
	Line   int
	// CallSite is the data-krate-comp token of the instance's call site
	// ("Card@src/pages/index.tsx:12:5"), set only with dev source locations.
	CallSite string
	// Class marks a lowered React class component (see Annotations.IsLoweredClass).
	Class bool
	// Boundary marks a lowered class that is an error boundary.
	Boundary bool

	// SSR-evaluated components: prop-driven with no signals.
	// The emitter uses SSREval to render these at build time.
	IsSSREval bool
	// SlotRootAttrs is attribute text a <Slot> parent sets on the instance's
	// root element (see MergeRootAttrs).
	SlotRootAttrs   string
	SSREvalBindings map[string]jsvalue.Value
	// SSREvalLocals names the SSREvalBindings entries that are folded locals
	// (from LocalVars), not props: `props.<name>` must not read them.
	SSREvalLocals map[string]bool
	// UseIDs are the useId() values of the component's own body, in call
	// order, as the local fold resolved them. SSREval hands out the same
	// values so the HTML and the hydration code agree.
	UseIDs []string
	// SSREvalAttrs holds the call-site attribute expressions of an SSREval
	// component, so props the IR folder cannot represent (JSX values) are
	// evaluated by the SSR evaluator itself.
	SSREvalAttrs map[string]ast.Expr
	// SSREvalCaller holds the caller's build-time values the JSX-valued
	// attributes read, since they are written in the caller's scope.
	SSREvalCaller map[string]jsvalue.Value
	// ContextValues holds the build-time constant provider values (and
	// folded defaults) in scope at this instance, keyed by context binding, so
	// SSR evaluation reads the nearest provider instead of the default.
	ContextValues map[string]jsvalue.Value
	// childrenContext is the provider state at this instance's
	// {props.children} placeholder, applied to its call-site children.
	childrenContext *contextOverlay
	// heldForChildren marks a client instance that needed no client JS of its
	// own and stayed client only because its call site passes components;
	// inert is set once those turn out to render static as well.
	heldForChildren bool
	inert           bool
	// LocalVars holds build-time folded local constants (including cva/cn class
	// strings); they are merged into SSREvalBindings so SSR-evaluated components
	// resolve local variables such as `const classes = cn(cva(...))`.
	LocalVars map[string]jsvalue.Value
	// JSXLocals names locals initialised with JSX; they have no build-time
	// value but are rendered into the HTML where they are read.
	JSXLocals map[string]bool
	// RestProps holds the call-site attributes collected by the component's
	// rest parameter (e.g. `{ className, ...props }`), so SSREval can expand a
	// `{...props}` spread on an intrinsic element. RestPropsName is that
	// parameter's local name.
	RestProps     map[string]ast.Expr
	RestPropsName string

	// CallSiteChildren stores the raw JSX children from the call site.
	// For SSREval components, the emitter evaluates these via SSREval and
	// passes them as the "children" binding. For signal components, they
	// are used to fill {props.children} slots in emitClient.
	CallSiteChildren []ast.JSXChild

	// RendererChildrenJS is the `() => [...]` children thunk of a renderer
	// boundary component (see IsRendererFn), in the reactive h() form and
	// evaluated in the caller's hydration scope. Its call-site children are
	// not rendered or bound otherwise.
	RendererChildrenJS string

	// ChildCopyStarts is CallSiteCopyStarts for an SSREval component, whose
	// call-site slots are Children.
	ChildCopyStarts []int

	// CallSiteSlots stores the tree-processed call site children.
	// These are used by emitClient to replace <!--__children__--> placeholders
	// with properly-rendered (and hydrated) child component output.
	CallSiteSlots []SlotNode

	// CallSiteCopyStarts holds, for a component whose body renders
	// `{children}` more than once, the offsets in CallSiteSlots where each
	// extra copy of the call-site slots starts. Every copy has its own
	// hydration keys; copy 0 is CallSiteSlots[:first offset].
	CallSiteCopyStarts []int

	// CallSiteChildrenText holds the compile-time text of the call-site
	// children when they are fully static (e.g. the template literal passed to
	// <Code>{`...`}</Code>). SSREval uses it so <SyntaxHighlight> can chroma-
	// highlight the original code instead of already-rendered HTML.
	CallSiteChildrenText string
	// CallSiteChildrenIsString is set when the call site passes a single text
	// child (`<T>Hello</T>` or `<T>{"Hello"}</T>`), which React passes as a
	// string: props.children is CallSiteChildrenText, not markup.
	CallSiteChildrenIsString bool

	// ReturnSlots stores the tree-processed slots of the component's own
	// return-statement JSX. Used by SSREval components so interactive client
	// components nested inside a signal-less wrapper are still emitted through
	// the tree path (preserving data-k/data-kh hydration markers) instead of
	// being rendered as flat static HTML.
	ReturnSlots []SlotNode
}

// ComponentTree
type ComponentTree struct {
	Root         *ComponentNode
	HasLinks     bool
	Pages        map[string]*ComponentNode
	RuntimeStore *RuntimePropStore
	Functions    map[string]*ast.FnDecl
	// ComponentSources maps component function names to the files that
	// define them (the dev component inspector reads it).
	ComponentSources map[string]string
	// CVAFactories holds module-wide `const X = cva(...)` specs so the emitter
	// can fold variant calls in prop-driven (SSREval) components.
	CVAFactories map[string]*CVASpec
	// ContextDefaults holds module-wide `const X = createContext(v)` defaults so
	// the emitter can fold `X.useContext()` during SSREval.
	ContextDefaults map[string]jsvalue.Value
	// ModuleConstInits holds module-level constant initializers (entry module
	// plus imports) so SSREval resolves module constants.
	ModuleConstInits map[string]ast.Expr
	// ModuleRun is what module-level statements that change bindings left
	// behind, so SSREval reads the same values the builder folded.
	ModuleRun *ModuleRun
	// SharedModuleVars are `var NAME=init` declarations for module-level
	// `let`/`var` bindings used by client code. They are emitted once at the
	// top of the page script so every component closes over the same variable.
	SharedModuleVars []string
	// ModuleInit runs the client modules' top-level setup code once per page
	// load, ahead of the component scopes (see module_init.go).
	ModuleInit []string

	// ExternalComponents are unresolved JSX components imported from bare npm
	// packages. Krate cannot statically evaluate arbitrary React libraries, so
	// the build emits a placeholder and a runtime bundle that mounts them.
	ExternalComponents []ExternalComponent

	// Warnings holds non-fatal problems collected while building the tree (for
	// example, an unresolved component that will not render). Each carries the
	// file:line:col of the offending node, its source line and a hint, with
	// Severity set to diag.SeverityWarning. The build prints them to stderr.
	Warnings []diag.Diagnostic

	// CSSSignalsCSS is the generated stylesheet for every CSS signal scope
	// compiled into this tree (empty when none). The build appends it to the
	// page's own CSS so it lands in the hashed external stylesheet.
	CSSSignalsCSS string
	// HasCSSSignals is true when the tree compiled at least one CSS signal scope
	// or condition. Unlike scanning the emitted CSS for a class prefix, this is
	// authoritative and drives the per-variant stylesheet split and UA siblings.
	HasCSSSignals bool
	// NoJSFallbackCSS is the `@supports not selector(:has(*))` reveal-all rule
	// (empty when none). The build wraps it in <noscript> for legacy/hybrid
	// modes so panels stay visible when scripting is disabled on engines that
	// also lack :has().
	NoJSFallbackCSS string
	// NeedsCSSARIA is true when a CSS signal scope uses a role that requires the
	// tiny ARIA micro-runtime (tabs/listbox/disclosure) to keep synthesized
	// aria-selected/aria-expanded in sync. False means the page stays zero-JS.
	NeedsCSSARIA bool
	// Errors holds hard errors for CSS signals that could not be compiled
	// (unsupported trigger element, dynamic class, state read as text, ...). A
	// non-empty set must fail the build: there is no fallback.
	Errors []error
}

// RuntimePropStore
type RuntimePropStore struct {
	Components map[string]any
	Counter    int
}

func NewRuntimePropStore() *RuntimePropStore {
	return &RuntimePropStore{
		Components: make(map[string]any),
	}
}

// ComponentSignature - serializable metadata for SPA reconciliation
type ComponentSignature struct {
	// BodyPos is ComponentNode.BodyPos.
	BodyPos         map[string]BodyPos
	ComponentID     SlotID
	Tier            ComponentTier
	Signals         []SignalDecl
	Handlers        []HandlerDecl
	RefBindings     []RefBinding
	Effects         []string
	Memos           []string
	ExtraVars       []string
	PropsRegs       []PropsReg
	PureDecls       map[string]string
	PreSignalVars   []string
	FuncPropAliases []string
	IslandBoot      []string
	BodyUses        []string
	Children        []SlotID
	SlotBindings    []SlotBinding
	AttrBindings    []AttrBinding
	// Boundary is the stream ID of the innermost <Suspense> boundary whose
	// content holds this instance ("" outside any boundary).
	Boundary string
	// Lazy marks an instance of a lazy() component; LazyName is its name.
	// Its hydration code (and its descendants') is loaded as a separate chunk.
	Lazy     bool
	LazyName string
	// InLists names the list slots whose rows contain this component. When
	// such a list is bound at runtime the rows (and this component) are
	// rendered and adopted by the list, so the signature is not hydrated.
	InLists []SlotID

	// ParentID is the enclosing client component, empty at the top level
	// (React's parent fiber). Hydration declares it so React effects run
	// children before parents and errors reach the nearest boundary.
	ParentID SlotID
	// Conds lists the conditional branches the component renders inside,
	// outermost first. Effects of a component in a hidden branch are cleaned
	// up and re-run when the branch is shown again.
	Conds []CondBranch
	// ListSlot is the innermost list slot whose items contain the component;
	// replacing that list's content on the client unmounts the component.
	ListSlot SlotID

	// Owner-tree links for class pages (see renderer/owner_emit.go). Name is
	// the component name; CreatorID the component whose render created this
	// element (it differs from ParentID for props.children); CondID and
	// OwnerBranch the innermost conditional slot and branch ("c" or "a").
	Name        string
	CreatorID   SlotID
	CondID      SlotID
	OwnerBranch string
	// Class marks a lowered React class component; pages that render one use
	// the owner tree.
	Class bool

	// RouteScope is the layout/template boundary id the component belongs to
	// ("" for page components). The SPA router skips the hydration of scopes
	// whose layout stayed mounted across a soft navigation.
	RouteScope string

	// Source is the module that defines the component ("" when unknown).
	Source string
}

// CondBranch names one branch ("c" consequent, "a" alternate) of a
// conditional slot and whether it is the branch rendered on the server.
type CondBranch struct {
	SlotID         SlotID
	Branch         string
	InitiallyShown bool
	// Boundary marks a Suspense boundary's branch: the component's effects
	// wait for the reveal, but it is not remounted.
	Boundary bool
}

// SlotBinding - describes a content binding for hydration
// SlotBinding maps a slot ID to its type and expression source, so the hydrate
// code can generate createEffect calls to bind signals to DOM text nodes.
type SlotBinding struct {
	SlotID  SlotID
	Type    string   // "text", "expr", "conditional", "list"
	ExprJS  string   // JS expression to evaluate (e.g. "count()" or "(x() > 0 ? ... : ...)")
	Signals []string // signal names this binding depends on
	// List is set for list slots bound through the keyed list runtime.
	List *ListBinding
	// File and Pos locate the bound expression in its source, when known.
	File string
	Pos  ast.Pos
}

// Helpers

// itoa is a simple int-to-string conversion.
func itoa(i int) string {
	return fmt.Sprintf("%d", i)
}

// sanitizeTagName converts a tag name to a safe slot ID segment.
func sanitizeTagName(name string) string {
	name = strings.ReplaceAll(name, ".", "-")
	name = strings.ReplaceAll(name, "/", "-")
	name = strings.ReplaceAll(name, ":", "-")
	return name
}

// ExternalImport records a binding imported from a bare npm package.
type ExternalImport struct {
	Source    string
	Local     string
	Remote    string
	Default   bool
	Namespace bool
	// ReactIsland marks a binding from a user module that needs React's render
	// model (it calls hooks of an npm React library). Source is then the
	// module's absolute path and the tag renders as an island bundling it.
	ReactIsland bool
	// ClientOnly skips the build-time server render of the island.
	ClientOnly bool
	// RealReact runs the island on real react and react-dom (a React
	// reconciler library) instead of the Preact alias.
	RealReact bool
}

// ExternalComponent is an unresolved package component that is mounted at
// runtime instead of being statically rendered.
type ExternalComponent struct {
	ID      string
	Source  string
	Local   string
	Members []string
	// Namespace is set when Local is a namespace import.
	Namespace bool
	Props     map[string]any
	// Subtree is the serialized JSX for the whole external subtree (captured at
	// the topmost external component), rendered by the runtime island.
	Subtree string
	// PropsJS is a JS object literal of page-scope signal values the subtree
	// reads (key -> value expression), evaluated in the page's hydration scope.
	PropsJS string
	// SSRPropsJS is the build-time initial-value object used for server
	// rendering. SSRPropsKnown is false when a prop only exists at runtime
	// (for example an unknown signal initial or a function-valued prop), in
	// which case the island stays client-only.
	SSRPropsJS    string
	SSRPropsKnown bool
	// ReactIsland is set when the island runs a user module that needs React's
	// render model (see ExternalImport.ReactIsland).
	ReactIsland bool
	// ClientOnly means the island has no server render: its package creates
	// the markup (styles) in the browser.
	ClientOnly bool
	// RealReact is set for an island that runs on real react and react-dom. It
	// is rendered in the browser only; Fallback is the text shown until then.
	RealReact bool
	Fallback  string
	// Hydrate is the client directive that defers mounting: "" (at load),
	// "visible" or "idle".
	Hydrate string
	// File/Line/Col locate the usage for diagnostics; Offset is the byte offset
	// of the island's opening `<` in File.
	File   string
	Line   int
	Col    int
	Offset int
}
