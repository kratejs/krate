package irtree

import (
	"fmt"
	"path/filepath"
	"sort"
	"strings"

	"github.com/kratejs/krate/packages/compiler/ast"
	"github.com/kratejs/krate/packages/compiler/internal/csssignals"
	"github.com/kratejs/krate/packages/compiler/internal/diag"
	"github.com/kratejs/krate/packages/compiler/internal/jsvalue"
	"github.com/kratejs/krate/packages/compiler/internal/resolver"
	"github.com/kratejs/krate/packages/compiler/internal/syntaxhighlight"
)

// resourceSentinel marks a localSignals entry as a createResource getter so
// evalConstWithSignals can resolve its status members (.loading/.state/.error)
// during SSR while the getter itself is still treated as reactive.
var resourceSentinel = &ast.Identifier{Name: "__krate_resource__"}

// isResourceSentinel reports whether expr is the resource getter marker.
func isResourceSentinel(expr ast.Expr) bool {
	if id, ok := expr.(*ast.Identifier); ok {
		return id.Name == "__krate_resource__"
	}
	return false
}

// contextMarkerPrefix prefixes a `createContext(default)` binding name in the
// localProps table so `Ctx.useContext()` folds to its default during SSG.
const contextMarkerPrefix = "__krate_context__"

// contextPropPrefix marks the synthetic prop that carries a dynamic context
// value across a component boundary.
const contextPropPrefix = "__krate_ctx_"

// BuildOptions configures IR construction.
type BuildOptions struct {
	// SourcePositions records where each statement a client component's
	// hydration scope replays (body declarations, effects) is in the source,
	// in ComponentNode.BodyPos, so a dev or source-mapped build can map the
	// generated code back to its lines.
	SourcePositions bool
	// PageParams are the dynamic-route params of the entry page (name ->
	// value, or the placeholder a template carries for it). The page's own
	// props include them as `params`, so a wrapper that forwards `{...props}`
	// to the page body passes them on.
	PageParams map[string]string
	// PageParamsDynamic marks PageParams as build-time placeholders for a
	// dynamic route template, so client hydration reads window.__KRATE_PARAMS__
	// instead of baking the sentinel strings.
	PageParamsDynamic bool
	// RoutePath is the URL path of the entry page ("/blog/hello", or
	// "/blog/__KRATE_PARAM_slug__" in a dynamic route's template). The router
	// hooks (usePathname, useParams, ...) fold to it. Empty for a layout.
	RoutePath string
	// CodeTheme is the chroma theme used to highlight <Code>/<SyntaxHighlight>
	// at build time. The markup is the same for every theme; the colours come
	// from syntaxhighlight.ThemeCSS. Empty selects the default theme.
	CodeTheme string
	// IDPrefix namespaces the compact slot IDs emitted into data-k markers and
	// hydration JS. It must be set when a build is merged with another build
	// (e.g. a layout merged into a page) so the two ID spaces can't collide.
	// Use a character outside the base62 alphabet (e.g. "_") so it can never
	// clash with an unprefixed ID.
	IDPrefix string
	// AggressiveDCE drops local helper functions the reference scan cannot
	// prove are used, instead of conservatively emitting every local function
	// declaration. It can shrink hydration bundles but risks dropping a
	// function referenced only from verbatim-emitted body fragments, so it is
	// opt-in (config `dce.aggressive`).
	AggressiveDCE bool
	// Compat selects how CSS-signal stylesheets are emitted (modern/legacy/
	// hybrid) for browser compatibility. The zero value is StyleModern.
	Compat csssignals.StyleMode
	// GoComponents maps imported local names to Go components (from `.go`
	// imports), so the builder lowers <Card/> into a GoComponentSlot.
	GoComponents map[string]GoComponentRef
	// ExternalImports maps a bare-package import binding to its module, so an
	// unresolved JSX component from a package is mounted at runtime.
	ExternalImports map[string]ExternalImport
	// LocalComponentImports lists relative-path import bindings. An external
	// island cannot render them, so the builder warns when its subtree
	// references one.
	LocalComponentImports map[string]bool
	// ModuleConsts and ModuleConstInits extend the entry module's module-level
	// constants with values collected from imported modules (including
	// `export { a as b }` aliases), so imported literals fold in page and
	// component expressions. Entry-module values take precedence on collision.
	ModuleConsts     map[string]string
	ModuleConstInits map[string]ast.Expr
	// ModuleRun holds what the imported modules' top-level code left behind:
	// the final values of bindings it changes, and the bindings it leaves
	// unknown (see modulerun.go).
	ModuleRun *ModuleRun
	// ModuleBuildOnly names module constants only a compiled dependency
	// declares. They fold at build time, but the page script never declares
	// them: the browser reads them from the bundled package.
	ModuleBuildOnly map[string]bool
	// ModuleDeclOnly names imported `var X;` bindings that only a module
	// statement initializes (a lowered TS namespace). ModuleNamespaces maps a
	// namespace-import binding (`import * as ns`) to its exports (name ->
	// binding). ModuleStmts are the imported modules' top-level statements.
	ModuleDeclOnly   map[string]bool
	ModuleNamespaces map[string]map[string]string
	ModuleStmts      []ast.Stmt
	// ModuleLets names the imported modules' top-level `let`/`var` bindings:
	// module state every component on the page shares.
	ModuleLets map[string]bool
	// ClientModuleStmts are the client modules' top-level setup statements in
	// module dependency order, replayed in the page script (module_init.go).
	// VendorLocals names the bindings the page script gets from the vendor
	// bundle.
	ClientModuleStmts []ClientModuleStmt
	VendorLocals      map[string]bool
	// ActionURLs maps an imported server-action binding to its POST endpoint.
	// The binding is a client proxy at runtime, but SSR renders the URL so
	// forms work without JavaScript.
	ActionURLs map[string]string
	// BoundaryThrows renders the listed error boundary instances in their
	// fallback state (see boundary_build.go).
	BoundaryThrows map[SlotID]BoundaryThrow
	// BasePath is the site base path ("" or "/prefix") that <Link> adds to a
	// root-relative href.
	BasePath string
	// EvalJS evaluates a self-contained pure JS expression with the host JS
	// engine. It is used only as a fallback for known, side-effect-free
	// expressions that the Go const interpreter cannot model.
	EvalJS func(code string) (string, error)
	// TransformIcon lowers an <Icon> whose name became known after static
	// folding (for example a map parameter substituted into name={item.icon}).
	// The build pipeline supplies the resolver; nil leaves the icon unresolved.
	TransformIcon func(*ast.JSXElement) *ast.JSXElement
	// TransformImage is the equivalent late lowering hook for <Image>.
	TransformImage func(*ast.JSXElement) (*ast.JSXElement, []HookDiag)
}

// Build constructs a ComponentTree from a parsed program and its annotations
// using default options.
func Build(prog *ast.Program, ann *Annotations) *ComponentTree {
	return BuildWithOptions(prog, ann, BuildOptions{})
}

// BuildWithOptions constructs a ComponentTree from a parsed program and its
// annotations using the given options.
func BuildWithOptions(prog *ast.Program, ann *Annotations, opts BuildOptions) *ComponentTree {
	entryFn := ann.Functions[ann.EntryPoint]
	if entryFn == nil {
		return &ComponentTree{
			Root:         &ComponentNode{Name: "_empty", Tier: TierStatic},
			RuntimeStore: NewRuntimePropStore(),
		}
	}

	builder := newBuilder(prog, ann, opts)
	builder.checkLazyComponents()
	builder.seedPageParams(entryFn, opts.PageParams)
	root := builder.buildComponentNode(entryFn, "")
	root.SourceFile = ann.SourceFile
	builder.warnSuspendOutsideBoundary(entryFn, entryFn.Position)
	return builder.finishTree(root)
}

// newBuilder prepares the build-global state for one IR construction.
func newBuilder(prog *ast.Program, ann *Annotations, opts BuildOptions) *builder {
	codeTheme := opts.CodeTheme
	if codeTheme == "" {
		codeTheme = syntaxhighlight.DefaultTheme
	}
	moduleConsts, moduleConstInits, moduleRun := mergedModuleConstants(prog, opts)
	typedConsts, constReasons := typedModuleConstsReasons(moduleConstInits, moduleConsts, moduleRun, ann.Functions, routeHookValues(opts.RoutePath, opts.PageParams))
	b := &builder{
		functions:         normalizeComponentFns(ann.Functions),
		ann:               ann,
		idCounter:         make(map[string]int),
		instanceCounts:    make(map[string]int),
		elementCounts:     make(map[string]int),
		slotIDMap:         make(map[string]SlotID),
		slotCounts:        make(map[string]int),
		moduleConsts:      typedConsts,
		moduleConstWhy:    constReasons,
		moduleRun:         moduleRun,
		moduleConstInits:  moduleConstInits,
		moduleStmts:       append(append([]ast.Stmt(nil), opts.ModuleStmts...), collectModuleStmts(prog)...),
		moduleLets:        collectModuleLets(prog),
		moduleDeclOnly:    mergeDeclOnly(prog, opts),
		moduleBuildOnly:   opts.ModuleBuildOnly,
		moduleNS:          opts.ModuleNamespaces,
		clientStmts:       opts.ClientModuleStmts,
		clientStmtKeys:    clientStmtKeys(opts.ClientModuleStmts),
		vendorLocals:      opts.VendorLocals,
		entryProg:         prog,
		cvaFactories:      mergeCVAFactories(ann.CVAFactories, prog),
		contextDefaults:   mergeContextDefaults(ann.ContextDefaults, prog),
		codeTheme:         codeTheme,
		idPrefix:          opts.IDPrefix,
		basePath:          opts.BasePath,
		aggressiveDCE:     opts.AggressiveDCE,
		compat:            opts.Compat,
		goComponents:      opts.GoComponents,
		externalImports:   opts.ExternalImports,
		localImports:      opts.LocalComponentImports,
		actionURLs:        opts.ActionURLs,
		boundaryThrows:    opts.BoundaryThrows,
		evalJS:            opts.EvalJS,
		transformIcon:     opts.TransformIcon,
		transformImage:    opts.TransformImage,
		routeHooks:        routeHookValues(opts.RoutePath, opts.PageParams),
		pageParams:        opts.PageParams,
		pageParamsDynamic: opts.PageParamsDynamic,
		sourcePositions:   opts.SourcePositions,
	}
	for name := range b.moduleDeclOnly {
		// Declared here, assigned by a module statement: shared mutable state.
		b.moduleLets[name] = true
	}
	// A lazy() component's scope moves to its own chunk, outside the page
	// script that declares the shared state, so a page with one keeps a copy
	// of imported module state per component.
	if len(ann.LazyComponents) == 0 && len(opts.ModuleLets) > 0 {
		entry := collectModuleConstInits(prog)
		for name := range opts.ModuleLets {
			if _, own := entry[name]; !own {
				b.moduleLets[name] = true
			}
		}
	}
	if entryFn := ann.Functions[ann.EntryPoint]; entryFn != nil {
		b.expansion = []expansionFrame{{name: entryFn.Name}}
	}
	return b
}

// finishTree validates the module's functions and assembles the tree around
// the built root.
func (b *builder) finishTree(root *ComponentNode) *ComponentTree {
	ann := b.ann
	// Validate that every construct in the module's functions is supported by
	// the JS code generator. Unsupported nodes become hard build errors rather
	// than being silently dropped from the emitted hydration/SSR code.
	// Functions are visited in name order so the error list is deterministic;
	// an aliased function (an import alias maps to the same declaration) is
	// validated once.
	fnNames := make([]string, 0, len(ann.Functions))
	for name := range ann.Functions {
		fnNames = append(fnNames, name)
	}
	sort.Strings(fnNames)
	checked := make(map[*ast.FnDecl]bool, len(fnNames))
	for _, name := range fnNames {
		fn := ann.Functions[name]
		if fn == nil || checked[fn] {
			continue
		}
		checked[fn] = true
		// Compiled dependencies (node_modules) are bundled into islands by
		// esbuild and never re-emitted by this generator, so constructs it
		// cannot emit (immer's `class DraftMap` inside enableMapSet) are
		// harmless there.
		if resolver.IsCompiledDependency(filepath.ToSlash(ann.ComponentSources[name])) {
			continue
		}
		b.srcFn = name
		b.codegenErrs = append(b.codegenErrs, codegenIssues(fn, func(pos ast.Pos, msg, hint string) error {
			return b.diagAt(pos, diag.SeverityError, msg, hint)
		})...)
		b.srcFn = ""
	}

	errs := make([]error, 0, len(b.cssErrs)+len(b.buildErrs)+len(b.codegenErrs))
	errs = append(errs, b.cssErrs...)
	errs = append(errs, b.buildErrs...)
	errs = append(errs, b.codegenErrs...)
	errs = append(errs, b.markupErrs...)

	b.reportClassNotes()

	cssSignals, noJSFallback := b.cssStylesheets()
	moduleInit := b.moduleInitBlock()
	return &ComponentTree{
		Root:             root,
		HasLinks:         b.hasLinks,
		RuntimeStore:     b.runtimeProps,
		Functions:        ann.Functions,
		ComponentSources: ann.ComponentSources,
		CVAFactories:     b.cvaFactories,
		ContextDefaults:  b.contextDefaults,
		ModuleConstInits: b.moduleConstInits,
		ModuleRun:        b.moduleRun,
		SharedModuleVars: b.sharedModuleVars,
		ModuleInit:       moduleInit,
		CSSSignalsCSS:    cssSignals,
		HasCSSSignals:    len(b.cssCollected) > 0 || len(b.cssConditions) > 0,
		NoJSFallbackCSS:  noJSFallback,
		NeedsCSSARIA:     b.cssNeedsARIA,
		Errors:           errs,

		ExternalComponents: b.externals,
		Warnings:           b.warnings,
	}
}

// cssStylesheets returns the generated CSS signal stylesheet (mode-aware) and
// the no-JS fallback (empty when the tree has no CSS signals). Legacy mode never
// uses :has(), so its fallback is unconditional; hybrid must gate on :has() so a
// modern browser with scripting off keeps native :has() behavior.
func (b *builder) cssStylesheets() (stylesheet, noJSFallback string) {
	if len(b.cssCollected) == 0 && len(b.cssConditions) == 0 {
		return "", ""
	}
	scopes := make([]*csssignals.Scope, 0, len(b.cssCollected))
	for _, s := range b.cssCollected {
		scopes = append(scopes, s)
	}
	sort.Slice(scopes, func(i, j int) bool { return scopes[i].Index < scopes[j].Index })
	conditions := append([]*csssignals.Condition(nil), b.cssConditions...)
	sort.SliceStable(conditions, func(i, j int) bool {
		if a, c := conditions[i].OwningScope().Index, conditions[j].OwningScope().Index; a != c {
			return a < c
		}
		return conditions[i].ExprIdx < conditions[j].ExprIdx
	})
	stylesheet = csssignals.StylesheetMode(scopes, conditions, b.compat)
	if b.compat == csssignals.StyleLegacy {
		noJSFallback = csssignals.RevealCSS(scopes, conditions)
	} else {
		noJSFallback = csssignals.NoHasFallback(scopes, conditions)
	}
	return stylesheet, noJSFallback
}

// componentCtx is the build state scoped to the component instance being
// built. The builder embeds the active context; buildComponentNode pushes the
// caller's context on entry and pops it on exit, so nothing a component build
// changes here can leak into its parent or siblings. A child starts from a
// copy of its caller's context: the call-site inputs are set by
// buildComponentSlot before the push, and the render scope is replaced as the
// child's body is processed.
type componentCtx struct {
	// Call-site inputs.
	localProps     valueMap        // resolved props, params, locals and module consts (name -> value)
	loopBindings   valueMap        // unrolled for-loop variables of the iteration being built
	localFuncProps map[string]bool // prop names whose values are function references
	// propKeys holds the names the call site passed (nil outside a call
	// site). localProps also holds locals and module constants, so a
	// `props.X` read must not find an entry that is not one of these.
	propKeys map[string]bool
	// moduleSeeded tracks localProps keys populated from module constants or
	// route hooks so component locals always shadow them.
	moduleSeeded map[string]bool
	// jsxProps holds the call-site props whose value is JSX (or holds it), so
	// a `{props.X}` child can be rendered to markup for the server.
	jsxProps         map[string]jsxProp
	callSiteChildren []ast.JSXChild           // call-site children of the current component
	ownChildren      []ast.JSXChild           // the children the component being built was given
	constDerived     map[string]jsvalue.Value // derived context reads of a constant provider or default, with that value
	// restProps maps a rest (or whole-props) parameter name to the call-site
	// attributes it collects (attr name -> expression). Used to expand
	// `{...props}` spreads on intrinsic elements.
	restProps         map[string]map[string]ast.Expr
	pendingScopeProps map[string]scopeRef  // the parent's scope-valued props for the child build
	forceClient       bool                 // keep a wrapper client so call-site child slots hydrate
	useClientDepth    int                  // >0 while building inside a "use client" component
	stateFns          map[*ast.FnDecl]bool // project functions that create reactive state (hookstate.go)
	// liveProps names the props whose call-site value reads a caller signal;
	// they are registered as getters, so `<livePropsParam>.<name>` reads are
	// reactive in the child's hydration code.
	liveProps      map[string]bool
	livePropsParam string
	// contextScopes maps an active context name (as provided by a
	// `<Ctx.Provider value={scope}>` subtree) to the scope handle it carries, so
	// `const s = Ctx.useContext()` inside a descendant resolves `s.trigger(...)`.
	contextScopes map[string]scopeRef

	// Render scope of the component body.
	currentNode     *ComponentNode      // component whose slots are being built
	localFnBody     []ast.Stmt          // body of current component function for handler resolution
	localFnReactive map[localFnKey]bool // cache: local function (per component body) reads a signal
	localJSXInits   map[string]ast.Expr // locals whose JSX value statements built up (see localexec.go)
	localSignals    map[string]ast.Expr // component-local signal context (name -> initial expr)
	signalSetters   map[string]bool     // component-local signal setter names
	localParamNames map[string]bool     // component parameter names (destructured or not) for undefined folding
	// buildTimeNames holds the params and locals of the build-time-rendered
	// (SSREval) components whose return is being built. They have no binding
	// in the hydration scope a child's props registration runs in.
	buildTimeNames map[string]bool
	// buildTimeFn is the innermost of those components, for diagnostics.
	buildTimeFn     string
	refObjectVars   map[string]bool // component-local names bound to a useRef {current:...} object
	refCallbackVars map[string]bool // component-local names bound to a function (callback-ref targets)
	// shadow is the chain of nested lexical scopes active during an expression
	// walk. Names it declares shadow component-level signals and locals.
	shadow *bindingScope
	// contextValues holds the active provider value expression per context,
	// pushed while building a `<Ctx.Provider value={expr}>` subtree so a
	// dynamic value substitutes for `Ctx.useContext()` reads.
	contextValues map[string]ast.Expr
	// entryContextValues and entryContextMarkers are the context state the
	// component's return starts with (see recordChildrenContext).
	entryContextValues  map[string]ast.Expr
	entryContextMarkers map[string]jsvalue.Value
	// contextInitials holds the build-time value of each active dynamic
	// provider value, so a consumer deeper in the tree (where the value is
	// read through a forwarded getter prop) still gets its SSR initial.
	contextInitials map[string]jsvalue.Value
	// scopeHandles maps a local identifier (or `props.<name>`) to the CSS scope
	// it holds, so `x.trigger(v)` / `x.panel(v)` / `x.close()` spreads resolve
	// anywhere in any component (a handle can be passed to children as a prop).
	scopeHandles map[string]scopeRef
	// cssSignals is the analyzer for the component currently being walked, and
	// cssToken its per-instance token. Both are nil/"" outside a CSS signal
	// component. They drive trigger/panel interception in buildJSXSlot and the
	// controller/diagnostics collection.
	cssSignals *csssignals.Analyzer
	cssToken   string

	// Hydration bindings accumulated while building the component's slots.
	pendingHandlers  []HandlerDecl
	pendingAttrs     []AttrBinding
	pendingRefs      []RefBinding
	pendingPropsRegs []string // __krate_props["id"]={...} registrations for child components
}

// pushComponentCtx saves the active component context.
func (b *builder) pushComponentCtx() {
	b.ctxStack = append(b.ctxStack, b.componentCtx)
}

// popComponentCtx restores the context saved by the matching push.
func (b *builder) popComponentCtx() {
	n := len(b.ctxStack) - 1
	b.componentCtx = b.ctxStack[n]
	b.ctxStack[n] = componentCtx{}
	b.ctxStack = b.ctxStack[:n]
}

// builder holds state during IR construction. Per-component state lives in
// the embedded componentCtx; the fields below are build-global: inputs shared
// by every component, counters that keep IDs unique across the page, and the
// collected output (CSS, externals, diagnostics).
// localFnKey identifies a local function within one component body.
type localFnKey struct {
	body    *ast.Stmt
	name    string
	setters bool
}

type builder struct {
	componentCtx
	ctxStack []componentCtx

	// sourcePositions records ComponentNode.BodyPos (BuildOptions).
	sourcePositions bool

	// basePath is the site base path <Link> adds to a root-relative href.
	basePath string

	// locateOnly is non-zero while building slots that only locate nested
	// client components and are never emitted (a build-time evaluated
	// component's own return JSX); warnings about rendered output are skipped.
	locateOnly int
	// warnedBuildTimeProps dedupes KR8357 by registration id and prop name.
	warnedBuildTimeProps map[string]bool
	// propExprSlots collects the slots of the client component being built
	// that read a JSX prop, to attach the prop's component slots afterwards.
	propExprSlots []*ExprSlot
	// useIDRow is the keyed list row being built. Components inside it take
	// useId() values from one per-row sequence the runtime reproduces when it
	// renders or adopts the row, so server and client ids agree.
	useIDRow *useIDRow
	// forwardedScope is the scope a component built in the current body
	// provides around the body's own `{props.children}`, so a wrapper such as
	// `function MyTabs(p) { return <Tabs>{p.children}</Tabs> }` provides it to
	// its call-site children as well.
	forwardedScope scopeProvider
	// scopePartReach memoizes rendersScopePart per function.
	scopePartReach map[*ast.FnDecl]bool

	// runtimeReach memoizes reachesRuntimeComponent per function.
	runtimeReach   map[*ast.FnDecl]bool
	functions      map[string]*ast.FnDecl
	ann            *Annotations
	idCounter      map[string]int
	hasLinks       bool
	runtimeProps   *RuntimePropStore
	instanceCounts map[string]int // per-component-name instance counter
	boundaryThrows map[SlotID]BoundaryThrow
	slotCounter    int               // monotonic counter for compact slot IDs
	slotIDMap      map[string]SlotID // logical ID -> compact ID
	slotCounts     map[string]int    // per-parent dynamic-slot counters for sibling disambiguation
	// elementCounts is the per-parent tag counter for sibling disambiguation.
	// A component's walk clears it on entry and restores the caller's counts
	// on exit, so siblings after a child component keep unique IDs.
	elementCounts     map[string]int
	signalMemo        signalMemo          // object/array signal initials, one value per signal
	moduleConsts      valueMap            // module-level const values (name -> folded value)
	moduleConstWhy    map[string]string   // why a module const has no build-time value
	moduleRun         *ModuleRun          // outcome of module-level statements that change bindings
	routeHooks        valueMap            // router hooks folded to the page's route (see routehooks.go)
	pageParams        map[string]string   // entry page dynamic-route params
	pageParamsDynamic bool                // true when pageParams hold template placeholders
	pageParamValues   valueMap            // bound entry-page parameter values for client fallback
	moduleConstInits  map[string]ast.Expr // module-level const initializers (name -> expr)
	moduleStmts       []ast.Stmt          // entry module top-level statements that run code
	clientStmts       []ClientModuleStmt  // module setup code replayed in the page script
	clientStmtKeys    map[ast.Stmt]string // replay key of each client module statement
	vendorLocals      map[string]bool
	moduleLets        map[string]bool // module-level let/var bindings (mutable, so shared)
	moduleDeclOnly    map[string]bool // `var X;` bindings initialized by module statements
	moduleBuildOnly   map[string]bool // dependency constants the page script never declares
	moduleNS          map[string]map[string]string
	nsUse             map[string]map[string]bool
	sharedModuleVars  []string // hoisted declarations for moduleLets and their dependencies
	sharedSeen        map[string]bool
	moduleKeyPrefix   string                   // prefix of this build's __krateModule keys (see BuildModuleChunk)
	stateReaders      map[string]bool          // module helpers that read module state (sharedfns.go)
	moduleStmtsJS     []string                 // rendered moduleStmts (sharedfns.go)
	entryProg         *ast.Program             // the entry module (imports for KR8302)
	cvaFactories      map[string]*CVASpec      // module-level `const X = cva(...)` factories
	contextDefaults   map[string]jsvalue.Value // module-level `const X = createContext(v)` defaults
	codeTheme         string                   // chroma theme for compile-time <Code> highlighting
	idPrefix          string                   // namespace for compact slot IDs (merged builds)
	aggressiveDCE     bool                     // drop unreferenced local functions (opt-in)
	suspenseCount     int                      // monotonic counter for stable StreamID generation
	suspenseDepth     int                      // >0 while building <Suspense> content
	pendingLazy       *LazyComponent           // lazy() instance being built (see finishClientComponent)
	pendingLazyFn     *ast.FnDecl
	// rendererKids holds the call-site children of the renderer component
	// buildComponentSlot hands to buildClientComponentSlot.
	rendererKids []ast.JSXChild
	// rendererRegs holds the props registrations that carry renderer
	// children, whose components the registering scope declares.
	rendererRegs map[string]bool
	// propsRegs maps each filterable props registration (as emitted in
	// ExtraVars) to its entries; see ComponentNode.PropsRegs.
	propsRegs       map[string]PropsReg
	compat          csssignals.StyleMode      // CSS-signal stylesheet mode (modern/legacy/hybrid)
	goComponents    map[string]GoComponentRef // imported Go components (local name -> ref)
	externalImports map[string]ExternalImport // bare-package import bindings (local -> module)
	localImports    map[string]bool           // relative-path import bindings
	actionURLs      map[string]string         // server-action binding -> POST URL
	evalJS          func(string) (string, error)
	transformIcon   func(*ast.JSXElement) *ast.JSXElement
	transformImage  func(*ast.JSXElement) (*ast.JSXElement, []HookDiag)
	// dynamicListRows is non-zero while building rows for a runtime-bound list.
	// Maps nested in those rows must keep runtime list bindings.
	dynamicListRows int
	externals       []ExternalComponent // unresolved package components mounted at runtime
	warnings        []diag.Diagnostic   // non-fatal, positioned build warnings
	// snapshotPropWarned dedupes snapshot-prop warnings per component and props.
	snapshotPropWarned map[string]bool
	// eventDiagSeen dedupes event/form/ref warnings per source position.
	eventDiagSeen map[string]bool
	markupErrs    []error    // invalid tag/attribute names, children on void elements
	selectStack   [][]string // selected option values of enclosing <select> elements
	// svgDepth and metaDepth count the enclosing <svg> elements and <Head>
	// blocks: document metadata is not hoisted inside either.
	svgDepth int
	// derivedJSXDepth bounds nested inlining of derived JSX values.
	derivedJSXDepth int
	metaDepth       int
	// branchDepth counts enclosing conditional branches and list items;
	// metadata there stays in place (hoisting it needs a runtime head swap).
	branchDepth int

	// cssIndex assigns stable, page-unique indices to (component, var) scope
	// pairs so classes/CSS are deterministic across builds.
	cssIndex map[string]int
	// cssAnalyzers memoizes per-component CSS signal analysis (nil entries for
	// components without any CSS signal declaration).
	cssAnalyzers map[cssAnalyzerKey]*csssignals.Analyzer
	// cssActive counts the in-progress instances of each CSS signal component,
	// so a nested instance of the same component gets its own scope classes.
	cssActive  map[*ast.FnDecl]int
	cssEntered []*ast.FnDecl
	// scopeOverrides holds call-site option universes for compound scope-root
	// components (their namespaced parts): fn -> options/initial. Consulted by
	// cssAnalyzer so controllers/classes match the exact set of call-site parts.
	scopeOverrides map[*ast.FnDecl]scopeSpec
	// instanceInitial maps a CSS scope instance token to the initial option its
	// call site asked for (defaultValue / defaultOpen). The analyzer is shared by
	// every instance of a component, so per-instance state lives here.
	instanceInitial map[string]string
	// cssCollected holds every scope whose controller inputs were emitted, so
	// the tree can expose the exact set of stylesheets the page needs.
	cssCollected map[int]*csssignals.Scope
	// cssConditions holds deduped matched conditions whose wrappers were
	// emitted, keyed by wrapper class for cross-instance deduplication.
	cssConditions []*csssignals.Condition
	cssCondSeen   map[string]bool
	// cssNeedsARIA is set when any scope uses a role that needs the tiny ARIA
	// micro-runtime (tabs/listbox/disclosure). When false the page is zero-JS.
	cssNeedsARIA bool
	// cssErrs collects hard errors for CSS signals that cannot be compiled.
	// These fail the build: a CSS signal that cannot be expressed in CSS must be
	// replaced with createSignal by the author - silently hydrating it would
	// ship behaviour the author did not ask for.
	cssErrs []error
	// codegenErrs collects hard errors for AST constructs the JS code generator
	// does not support. They fail the build so no construct is silently dropped
	// from emitted hydration/SSR code.
	codegenErrs []error
	// buildErrs collects positioned hard errors raised while building slots
	// (unlowerable early returns, recursive component expansion, ...).
	buildErrs []error

	// expansion is the stack of component functions currently being expanded,
	// used to detect recursive components; recursiveExpansions counts every
	// re-entry so a diverging recursion is cut off with a diagnostic.
	expansion           []expansionFrame
	recursiveExpansions int
	recursionReported   map[string]bool
	// returnIssueReported dedupes unlowerable early-return diagnostics per
	// component function (a component may be instantiated many times).
	returnIssueReported map[*ast.FnDecl]bool
	// srcFn names the function whose AST is being walked when it differs from
	// the component node being built (a child's return walked for discovery),
	// so diagnostics resolve the right source file.
	srcFn string
}

func (b *builder) collectCSSScope(s *csssignals.Scope) {
	if b.cssCollected == nil {
		b.cssCollected = make(map[int]*csssignals.Scope)
	}
	b.cssCollected[s.Index] = s
}

func (b *builder) collectCSSCondition(c *csssignals.Condition) {
	if c == nil {
		return
	}
	if b.cssCondSeen == nil {
		b.cssCondSeen = make(map[string]bool)
	}
	if b.cssCondSeen[c.Class] {
		return
	}
	b.cssCondSeen[c.Class] = true
	b.cssConditions = append(b.cssConditions, c)
}

func (b *builder) collectCSSErr(component string, line int, reason string) {
	where := component
	if line > 0 {
		where = component + ":" + itoa(line)
	}
	b.cssErrs = append(b.cssErrs, fmt.Errorf(
		"createCSS* in %s: %s. Replace it with createSignal to use client JS, "+
			"or restructure so the state is only read in showIf panels and written by onClick triggers.",
		where, reason))
}

// cssSignalsOK reports whether a component's CSS primitives compile cleanly.
func (b *builder) cssSignalsOK(fn *ast.FnDecl) bool {
	a := b.cssAnalyzer(fn)
	return a != nil && a.OK()
}

// cssAnalyzer returns (and memoizes) the CSS signal analyzer for a component
// function. The analyzer is instance-independent. The result is nil when the
// component has no CSS signal declarations; callers must check OK() to tell a
// compilable component from one with errors.
func (b *builder) cssAnalyzer(fn *ast.FnDecl) *csssignals.Analyzer {
	if fn == nil {
		return nil
	}
	if b.cssAnalyzers == nil {
		b.cssAnalyzers = make(map[cssAnalyzerKey]*csssignals.Analyzer)
	}
	// An instance nested inside another instance of the same component must not
	// share its scope classes: the outer scope's descendant selectors would
	// otherwise react to the inner controls.
	depth := b.cssActive[fn]
	// Instances whose call-site option universe differs (two Dialogs with
	// different literal values) need their own analysis and scope classes.
	spec, hasSpec := b.scopeOverrides[fn]
	hasSpec = hasSpec && len(spec.options) > 0
	specKey := ""
	if hasSpec {
		specKey = strings.Join(spec.options, "\x01") + "\x02" + spec.initial
	}
	akey := cssAnalyzerKey{fn: fn, depth: depth, spec: specKey}
	if a, ok := b.cssAnalyzers[akey]; ok {
		return a
	}
	if b.cssIndex == nil {
		b.cssIndex = make(map[string]int)
	}
	indexFn := func(component, variable string) int {
		key := component + "\x00" + variable + "\x00" + itoa(depth) + "\x00" + specKey
		if idx, ok := b.cssIndex[key]; ok {
			return idx
		}
		idx := len(b.cssIndex)
		b.cssIndex[key] = idx
		return idx
	}
	var a *csssignals.Analyzer
	if hasSpec {
		a = csssignals.AnalyzePartsIn(b.idPrefix, fn.Name, fn.Body, indexFn, spec.options, spec.initial)
	} else {
		a = csssignals.AnalyzeIn(b.idPrefix, fn.Name, fn.Body, indexFn)
	}
	b.cssAnalyzers[akey] = a
	return a
}

// cssAnalyzerKey identifies a component's analysis at one nesting depth.
type cssAnalyzerKey struct {
	fn    *ast.FnDecl
	depth int
	spec  string
}

// sigMap returns the signal context for the current component being built.
// Component-local signals (from buildComponentNode) override the global page
// annotation signals so signal reads resolve to the correct initial values even
// when multiple components use the same signal name.
func (b *builder) sigMap() map[string]ast.Expr {
	if b.localSignals != nil {
		return b.localSignals
	}
	ann := b.ann
	return ann.Signals
}

// assignSlotID maps a logical slot ID to a compact base62 identifier.
// The compact ID is used in HTML data-k attributes, comment markers, and
// hydration JS so that HTML and JS always agree on slot IDs.
func (b *builder) assignSlotID(logical SlotID) SlotID {
	if logical == "" {
		return ""
	}
	if compact, ok := b.slotIDMap[string(logical)]; ok {
		return compact
	}
	b.slotCounter++
	compact := SlotID(b.idPrefix + toBase62(b.slotCounter))
	b.slotIDMap[string(logical)] = compact
	return compact
}

// toBase62 converts an integer to a base62 string (0-9a-zA-Z).
func toBase62(n int) string {
	const chars = "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ"
	if n == 0 {
		return "0"
	}
	var buf [16]byte
	i := len(buf)
	for n > 0 {
		i--
		buf[i] = chars[n%62]
		n /= 62
	}
	return string(buf[i:])
}

// nextDynamicSlot returns a unique logical slot ID for a dynamic child slot
// (text/expr/cond/list) of the given parent. Multiple dynamic slots under the
// same parent (e.g. two {expr} containers in one <p>) must not share a logical
// path or assignSlotID would map them to the same compact ID.
func (b *builder) nextDynamicSlot(parentID, kind string) SlotID {
	base := string(joinSlotID(parentID, kind))
	b.slotCounts[base]++
	n := b.slotCounts[base]
	if n == 1 {
		return SlotID(base)
	}
	return joinSlotID(parentID, kind+"."+itoa(n))
}

// CollectModuleConstants returns a module's top-level literal values and
// initializers. The build pipeline uses it to merge constants from imported
// modules so imported literals (and `export { a as b }` aliases) fold.
func CollectModuleConstants(prog *ast.Program) (map[string]string, map[string]ast.Expr) {
	return collectModuleConsts(prog), collectModuleConstInits(prog)
}

// mergedModuleConstants combines the entry module's constants with those
// supplied through BuildOptions. Entry-module values win on collision.
func mergedModuleConstants(prog *ast.Program, opts BuildOptions) (map[string]string, map[string]ast.Expr, *ModuleRun) {
	consts := collectModuleConsts(prog)
	inits := collectModuleConstInits(prog)
	for k, v := range opts.ModuleConsts {
		if _, ok := consts[k]; !ok {
			consts[k] = v
		}
	}
	for k, v := range opts.ModuleConstInits {
		if _, ok := inits[k]; !ok {
			inits[k] = v
		}
	}
	// The entry module's own top-level code runs first, so it decides a name
	// that both it and an imported module bind.
	return consts, inits, MergeModuleRuns(RunModule(prog, inits), opts.ModuleRun)
}

// CollectModuleDeclOnly returns the module-level `var X;` bindings declared
// without an initializer (a lowered TS namespace or merged declaration).
func CollectModuleDeclOnly(prog *ast.Program) map[string]bool {
	out := map[string]bool{}
	if prog == nil {
		return out
	}
	for _, stmt := range prog.Body {
		var vs *ast.VarStmt
		switch s := stmt.(type) {
		case *ast.VarStmt:
			vs = s
		case *ast.ExportStmt:
			if v, ok := s.Declaration.(*ast.VarStmt); ok {
				vs = v
			}
		}
		if vs == nil || vs.Kind == ast.VarConst {
			continue
		}
		for _, d := range vs.Decls {
			if d != nil && d.Name != "" && d.Init == nil && !d.IsDestructuring {
				out[d.Name] = true
			}
		}
	}
	return out
}

// CollectModuleStmts returns the top-level statements of prog that run code
// when the module loads.
func CollectModuleStmts(prog *ast.Program) []ast.Stmt { return collectModuleStmts(prog) }

func mergeDeclOnly(prog *ast.Program, opts BuildOptions) map[string]bool {
	out := CollectModuleDeclOnly(prog)
	for k := range opts.ModuleDeclOnly {
		out[k] = true
	}
	// A name with an initializer in the entry module is not declaration-only.
	for k := range collectModuleConstInits(prog) {
		delete(out, k)
	}
	return out
}
