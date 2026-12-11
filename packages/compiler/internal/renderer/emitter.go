package renderer

import (
	"bytes"
	"encoding/json"
	"fmt"
	"regexp"
	"runtime"
	"sort"
	"strconv"
	"strings"
	"sync"

	"github.com/kratejs/krate/packages/compiler/ast"
	"github.com/kratejs/krate/packages/compiler/internal/diag"
	"github.com/kratejs/krate/packages/compiler/internal/escape"
	"github.com/kratejs/krate/packages/compiler/internal/irtree"
	"github.com/kratejs/krate/packages/compiler/internal/jsvalue"
)

// EmitResult consolidates all page output from the emitter.
// SrcMark locates a piece of generated hydration code in its original source.
type SrcMark struct {
	File string
	Line int
	Col  int
	// Lines marks a statement that may span several generated lines (a
	// component body declaration or an effect): the map follows its lines
	// into the source instead of pointing every line at its first one.
	Lines bool `json:",omitempty"`
}

// SrcMarkPrefix opens the marker comment (/*@k:N*/) that GenerateNewHydrationJS
// leaves before mapped statements when EmitResult.TrackSources is set. N
// indexes EmitResult.SrcMarks; the build strips the markers and turns them
// into a source map.
const SrcMarkPrefix = "/*@k:"

// SrcMarkEnd closes the mapping the last marker started, so code after a
// mapped statement (an effect, a timer) is not attributed to it.
const SrcMarkEnd = "/*@k:end*/"

type EmitResult struct {
	strippedMeta *sync.Map
	// DevInspect makes GenerateNewHydrationJS register each client scope's
	// signals and hydration time for the component inspector (dev only).
	DevInspect bool
	// StaticRuntime makes GenerateNewHydrationJS call the runtime entry points
	// without probing for them: the build ships a runtime that exports
	// PageScriptCoreExports and PageScriptRouterExports.
	StaticRuntime bool
	// TrackSources makes GenerateNewHydrationJS leave source markers.
	TrackSources bool
	SrcMarks     []SrcMark
	HTML         string
	HeadHTML     string
	ScriptHTML   string
	StyleHTML    string
	Signatures   []irtree.ComponentSignature
	HasLinks     bool
	UsedFuncs    map[string]bool
	UsedCSS      map[string]bool
	// ListComponents are the client component functions referenced by dynamic
	// list slots (e.g. <Toast> in a .map() body). They're emitted into the
	// hydration scope so the runtime can re-render lists via h(Component, ...).
	ListComponents []*ast.FnDecl
	// Errors holds diagnostics for unsupported constructs encountered during
	// render. A non-empty set means the build must fail rather than ship
	// silently empty/wrong output.
	Errors []error
	// Warnings holds non-fatal findings of the emit, such as a slot that
	// renders empty because nothing can compute it.
	Warnings []diag.Diagnostic
	// GoRenders are build-time Go-component render requests; the build renders
	// them via the Go host and substitutes HTML at the markers.
	GoRenders []irtree.GoRenderRequest
	// IslandBootJS publishes page-scope signal values for external React
	// islands. It is emitted inside the page hydration IIFE (where those signals
	// are in scope) before the islands mount.
	IslandBootJS string
	// SharedModuleVars are declared once at the top of the page script, ahead
	// of the per-component scopes, so module-level let/var state is shared.
	SharedModuleVars []string
	// ModuleInit is the client modules' top-level setup code, run ahead of
	// the component scopes.
	ModuleInit []string
	// RuntimeChildren maps a runtime Go region id ("region-<id>") to the HTML
	// of its build-rendered static children. Emit never mutates the shared IR,
	// so the build attaches these to the region props itself.
	RuntimeChildren map[string]string
	// LazyChunks holds the hydration code of lazy() components, filled by
	// GenerateNewHydrationJS; the build writes each one to its own file.
	LazyChunks []LazyChunk
	// BoundaryThrows lists error boundaries whose subtree threw while the page
	// was built; the build re-renders them in their fallback state.
	BoundaryThrows []irtree.BoundaryThrow
	// BoundaryLink is set for a layout whose tree holds a lowered error boundary
	// around {children}; see FindBoundaryLink.
	BoundaryLink *BoundaryLink
	// Share turns on shared component scopes (see sharedscope.go).
	Share *ShareOptions
	// SharedScopes are the templates the page script calls, filled by
	// GenerateNewHydrationJS when Share is set.
	SharedScopes []SharedScope
}

// SlotOutput is the result of emitting a single slot node. Beyond HTML and
// signatures it carries subtree-local metadata (Head/Script/Style content) and
// orphan bindings, merged into the parent output in document order.
type SlotOutput struct {
	HTML       string
	Signatures []irtree.ComponentSignature
	HeadHTML   string
	ScriptHTML string
	StyleHTML  string
	Orphans    []orphanBinding
	GoRenders  []irtree.GoRenderRequest
	// Templates holds the <template data-kc> elements carrying the inactive
	// branch of each conditional in this subtree. They are hoisted to the end
	// of the page HTML so conditionals stay valid inside <table>, <ul>,
	// <select> or <p>; see emitConditionalSlot.
	Templates string
	// RuntimeChildren: see EmitResult.RuntimeChildren.
	RuntimeChildren map[string]string
	// BoundaryThrows: see EmitResult.BoundaryThrows.
	BoundaryThrows []irtree.BoundaryThrow
}

// inlineHTML returns the output's HTML with its hoisted templates appended,
// for consumers that keep only the HTML (props passed to a Go host, baked
// suspense content, meta capture).
func (o SlotOutput) inlineHTML() string {
	return o.HTML + o.Templates
}

// parallelMinChildren is the smallest sibling list worth spawning goroutines
// for. Below this the sequential path is used to avoid goroutine overhead.
// A var (not const) so tests can force one path or the other.
var parallelMinChildren = 8

// orphanBinding pairs a slot binding (collected from a static component's
// call-site children or a client component's call-site slots) with the ID of
// the client signature that is expected to own its signals.
type orphanBinding struct {
	owner irtree.SlotID
	bind  irtree.SlotBinding
	// lists names the list slots whose rows contain the binding's slot (see
	// ComponentSignature.InLists).
	lists []irtree.SlotID
}

// Emitter walks a ComponentTree and produces HTML + hydration metadata.
type Emitter struct {
	functions map[string]*ast.FnDecl
	// externalIslands maps an island's usage (component name and source
	// offset) to its id, for roots evaluated at build time.
	externalIslands map[string]string
	// clientStack tracks the ComponentIDs of client components currently being
	// emitted, so orphan bindings can be attached to the signature that owns
	// the signals they reference.
	clientStack []irtree.SlotID
	// orphans holds slot bindings for dynamic slots that live in a child/static
	// component's call-site children but reference the caller's signals.
	// They're attached to the owning signature in Emit().
	orphans []orphanBinding
	// unresolved lists expression slots emitted without a build-time value;
	// Emit warns about those no client binding fills in.
	unresolved []*irtree.ExprSlot
	// headHTML/scriptHTML/styleHTML accumulate <Head>/<Script>/<Style> content
	// captured by SSREval during signal-less component emission. walkMetaSlots
	// only reaches MetaSlots in the IR tree; SSREval'd wrappers (layouts, doc
	// shells) render their return JSX directly so their meta content must be
	// collected here and merged into the EmitResult.
	headHTML   string
	scriptHTML string
	styleHTML  string

	// IconResolver compiles an <Icon name="..."> to its SVG markup at SSR
	// time. It's wired by the build pipeline to resolve icons whose `name`
	// attribute is a runtime-evaluated expression (e.g. name={icon}). When
	// nil, dynamic-name icons are left as unknown components.
	IconResolver func(name string, attrs []*ast.JSXAttr) (string, bool)

	// ImageLowerer compiles an <Image> whose props a build-time component
	// passes through (`<Image {...props}/>`) once SSR evaluation has resolved
	// them for the call site. When nil, such an <Image> is an unknown component.
	ImageLowerer func(*ast.JSXElement) (*ast.JSXElement, []irtree.HookDiag)

	// EvalJS is wired by the build to the embedded QuickJS engine. It evaluates
	// self-contained JS expressions with full built-ins (Date, Math, String,
	// Number, ...) so server-component SSR computes globals like Date.now()
	// with real JS semantics instead of Go approximations.
	EvalJS func(code string) (string, error)
	// BasePath is the site base path <Link> adds to a root-relative href.
	BasePath string

	// GoComponents maps imported Go component names to their refs. Wired by the
	// build pipeline; SSREval renders them via the shared goCollector.
	GoComponents map[string]irtree.GoComponentRef

	// cvaFactories holds module-wide `const X = cva(...)` specs so variant calls
	// in prop-driven components fold to static class strings during SSREval.
	cvaFactories map[string]*irtree.CVASpec

	// contextDefaults holds module-wide `const X = createContext(v)` defaults so
	// `X.useContext()` folds during SSREval (no Provider exists at build time).
	contextDefaults map[string]jsvalue.Value

	// moduleConsts holds module-level `const X = <expr>` initializers so
	// SSREval resolves module constants referenced by signal-less components.
	moduleConsts map[string]ast.Expr
	// moduleRun holds what module-level statements that change bindings left
	// behind (see irtree.ModuleRun).
	moduleRun *irtree.ModuleRun

	// CodeTheme is the chroma theme used to highlight <Code>/<SyntaxHighlight>
	// during SSREval. The markup is the same for every theme; the colours come
	// from syntaxhighlight.ThemeCSS. Empty selects the default theme.
	CodeTheme string

	// errs collects diagnostics for unsupported constructs encountered during
	// emit (unknown IR slots, or SSR-evaluated expressions the evaluator could
	// not handle). They surface on EmitResult.Errors so the build fails instead
	// of silently emitting empty/wrong output.
	errs []error

	// goCollector accumulates build-time Go-component render requests from both
	// the slot path and SSREval, so the whole page is rendered in one host call.
	goCollector *goRenderCollector
	// strippedMeta records the <Head> slots whose components lost their
	// signatures as inert (shared with sub-emitters); walkMetaSlots drops the
	// hydration markers of their head tags. Reactive head content keeps them.
	strippedMeta *sync.Map

	// DevInspect adds the component inspector's markers (dev builds only;
	// see devmarks.go). devStack holds the keys of the instances being
	// emitted; componentSources the files components come from.
	DevInspect       bool
	devStack         []string
	componentSources map[string]string
}

// goRenderCollector accumulates Go-component render requests and hands out
// unique marker ids. Shared across the parallel sub-emitters of one page.
type goRenderCollector struct {
	mu   sync.Mutex
	n    int
	reqs []irtree.GoRenderRequest
}

func (c *goRenderCollector) enqueue(callID, name, props string) string {
	c.mu.Lock()
	defer c.mu.Unlock()
	c.n++
	id := "g" + strconv.Itoa(c.n)
	c.reqs = append(c.reqs, irtree.GoRenderRequest{ID: id, Name: name, Props: props, CallID: callID})
	return irtree.GoRenderMarker(id)
}

func (c *goRenderCollector) snapshot() []irtree.GoRenderRequest {
	c.mu.Lock()
	defer c.mu.Unlock()
	return append([]irtree.GoRenderRequest(nil), c.reqs...)
}

// addErr records an unsupported-construct diagnostic during emit.
func (e *Emitter) addErr(format string, args ...interface{}) {
	e.errs = append(e.errs, fmt.Errorf("unsupported render: "+format, args...))
}

// Errors returns the diagnostics collected during emit (may be empty).
func (e *Emitter) Errors() []error {
	return e.errs
}

// NewEmitter creates a new emitter.
func NewEmitter() *Emitter {
	return &Emitter{goCollector: &goRenderCollector{}, strippedMeta: &sync.Map{}}
}

// Emit walks the ComponentTree and produces an EmitResult.
func (e *Emitter) Emit(tree *irtree.ComponentTree) *EmitResult {
	e.functions = tree.Functions
	e.cvaFactories = tree.CVAFactories
	e.contextDefaults = tree.ContextDefaults
	e.moduleConsts = tree.ModuleConstInits
	e.moduleRun = tree.ModuleRun
	e.componentSources = tree.ComponentSources
	e.externalIslands = map[string]string{}
	for _, x := range tree.ExternalComponents {
		e.externalIslands[externalIslandKey(x.Local, x.Offset)] = x.ID
	}
	output := e.emitNode(tree.Root)

	// Merge subtree-local metadata and orphans collected during emit.
	e.headHTML += output.HeadHTML
	e.scriptHTML += output.ScriptHTML
	e.styleHTML += output.StyleHTML
	e.orphans = append(e.orphans, output.Orphans...)

	// Rows of a list bound by the keyed list runtime are rendered and adopted
	// by that list, so the components and bindings inside them must not also
	// hydrate on their own.
	managed := managedLists(output.Signatures, e.orphans)

	// Attach orphan bindings (dynamic slots in call-site children that
	// reference a caller's signals) to the signature that owns them: first try
	// the client component that enclosed the collection site, then fall back to
	// the first signature declaring the binding's signals.
	if len(e.orphans) > 0 {
		for _, o := range e.orphans {
			if inManagedList(o.lists, managed) {
				continue
			}
			if owner := findSignatureOwner(output.Signatures, o.owner, o.bind); owner >= 0 {
				output.Signatures[owner].SlotBindings = append(output.Signatures[owner].SlotBindings, o.bind)
			}
		}
	}
	if len(managed) > 0 {
		kept := output.Signatures[:0]
		for _, sig := range output.Signatures {
			if !inManagedList(sig.InLists, managed) {
				dropManagedElementBindings(&sig, managed)
				kept = append(kept, sig)
			}
		}
		output.Signatures = kept
	}

	// Collect client component functions referenced by dynamic list slots so
	// they can be emitted into the hydration scope. Without them, a .map()
	// body like <Toast/> compiles to h(Toast, ...) which throws ReferenceError.
	listComponents := collectListComponentFuncs(tree.Root, tree.Functions)

	if e.DevInspect {
		output.HTML += devIslandComments(tree)
	}
	return &EmitResult{
		DevInspect:       e.DevInspect,
		Warnings:         e.unboundSlotWarnings(output.Signatures),
		HTML:             output.HTML + output.Templates,
		HeadHTML:         e.headHTML,
		ScriptHTML:       e.scriptHTML,
		StyleHTML:        e.styleHTML,
		Signatures:       output.Signatures,
		HasLinks:         tree.HasLinks,
		SharedModuleVars: tree.SharedModuleVars,
		ModuleInit:       tree.ModuleInit,
		UsedFuncs:        make(map[string]bool),
		UsedCSS:          make(map[string]bool),
		ListComponents:   listComponents,
		strippedMeta:     e.strippedMeta,
		Errors:           e.errs,
		GoRenders:        append(output.GoRenders, e.goCollector.snapshot()...),
		RuntimeChildren:  output.RuntimeChildren,
		BoundaryThrows:   output.BoundaryThrows,
	}
}

// collectListComponentFuncs walks the component tree for ListSlots and returns
// the client component FnDecls their map bodies reference (deduplicated, in a
// stable order). Only client-tier components are included - static/server
// components are SSR-evaluated and don't exist as runtime functions.
func collectListComponentFuncs(root *irtree.ComponentNode, functions map[string]*ast.FnDecl) []*ast.FnDecl {
	seen := make(map[string]bool)
	var result []*ast.FnDecl
	var walk func(n *irtree.ComponentNode)
	walk = func(n *irtree.ComponentNode) {
		if n == nil {
			return
		}
		for _, child := range n.Children {
			if ls, ok := child.(*irtree.ListSlot); ok {
				for _, name := range ls.Components {
					if seen[name] {
						continue
					}
					fn := functions[name]
					if fn == nil {
						continue
					}
					seen[name] = true
					result = append(result, fn)
				}
			}
		}
		for _, child := range n.CallSiteSlots {
			if ls, ok := child.(*irtree.ListSlot); ok {
				for _, name := range ls.Components {
					if seen[name] {
						continue
					}
					fn := functions[name]
					if fn == nil {
						continue
					}
					seen[name] = true
					result = append(result, fn)
				}
			}
		}
		for _, child := range n.CallSiteSlots {
			if cs, ok := child.(*irtree.ComponentSlot); ok {
				walk(cs.Component)
			}
		}
		for _, child := range n.Children {
			if cs, ok := child.(*irtree.ComponentSlot); ok {
				walk(cs.Component)
			}
		}
	}
	walk(root)
	return result
}

// findSignatureOwner returns the index of the client signature whose ID
// matches the recorded owner AND declares all of the binding's signal reads.
// If the recorded owner is empty or doesn't declare the signals, the first
// client signature declaring all signals is used as a fallback. Returns -1
// when no signature can own the binding.
func findSignatureOwner(sigs []irtree.ComponentSignature, owner irtree.SlotID, bind irtree.SlotBinding) int {
	if owner != "" {
		for i, sig := range sigs {
			if sig.Tier == irtree.TierClient && sig.ComponentID == owner && declaresSignals(sig, bind.Signals) {
				return i
			}
		}
	}
	for i, sig := range sigs {
		if sig.Tier == irtree.TierClient && declaresSignals(sig, bind.Signals) {
			return i
		}
	}
	return -1
}

// declaresSignals reports whether the signature's declared signals include all
// of the given reads.
func declaresSignals(sig irtree.ComponentSignature, reads []string) bool {
	if len(reads) == 0 {
		return false
	}
	for _, s := range reads {
		owned := false
		for _, d := range sig.Signals {
			if d.Name == s {
				owned = true
				break
			}
		}
		if !owned {
			return false
		}
	}
	return true
}

// emitNode dispatches by component tier.
func (e *Emitter) emitNode(node *irtree.ComponentNode) SlotOutput {
	if node == nil {
		return SlotOutput{}
	}
	out := e.emitNodeMarked(node)
	if node.CallSite != "" && (node.Tier != irtree.TierRuntime || node.IsSSREval) {
		// Dev source locations: the instance's roots name its call site.
		out.HTML = MarkCompRoots(out.HTML, node.CallSite)
	}
	return out
}

// emitNodeMarked emits node with the component inspector's markers.
func (e *Emitter) emitNodeMarked(node *irtree.ComponentNode) SlotOutput {
	if !e.DevInspect {
		return e.emitNodeSlotted(node)
	}
	c := e.devNode(node)
	e.devStack = append(e.devStack, c.Key)
	out := e.emitNodeSlotted(node)
	e.devStack = e.devStack[:len(e.devStack)-1]
	if node.Tier == irtree.TierRuntime && !node.IsSSREval {
		// A region has no element at build time; it renders per request.
		c.Region = "region-" + string(node.ID)
		out.HTML = devComment(c) + out.HTML
		return out
	}
	return e.devMark(out, c)
}

// emitNodeSlotted emits node and merges the attributes of a <Slot> parent
// onto its root element.
func (e *Emitter) emitNodeSlotted(node *irtree.ComponentNode) SlotOutput {
	out := e.emitNodeTier(node)
	if node.SlotRootAttrs != "" {
		out.HTML = irtree.MergeRootAttrs(out.HTML, node.SlotRootAttrs)
	}
	return out
}

// emitNodeTier emits node by its tier.
func (e *Emitter) emitNodeTier(node *irtree.ComponentNode) SlotOutput {
	// SSR-evaluated components: use the SSREval engine with prop bindings
	if node.IsSSREval {
		return e.emitSSREvaluated(node)
	}
	switch node.Tier {
	case irtree.TierStatic:
		return e.emitStatic(node)
	case irtree.TierServer:
		return e.emitServer(node)
	case irtree.TierClient:
		return e.emitClient(node)
	case irtree.TierRuntime:
		return e.emitRuntime(node)
	default:
		return e.emitClient(node)
	}
}

// emitStatic - static component SSR

func (e *Emitter) emitStatic(node *irtree.ComponentNode) SlotOutput {
	var out SlotOutput
	for _, child := range node.Children {
		mergeSlotOutput(&out, e.emitSlotNode(child))
	}
	// A static component built through the tree path may render {props.children}
	// (e.g. a context-providing root or a scope-part component); fill the
	// placeholder with its call-site slots, like emitClient.
	// The placeholder sits in a hoisted <template> when it is inside the
	// hidden branch of a conditional, so templates are spliced as well.
	if (strings.Contains(out.HTML, "<!--__children__-->") || strings.Contains(out.Templates, "<!--__children__-->")) && len(node.CallSiteSlots) > 0 {
		callSiteOut, _ := e.spliceCallSiteChildren(&out, node)
		mergeSlotOutput(&out, callSiteOut)
	}
	return out
}

// spliceCallSiteChildren replaces the children placeholders in out with the
// rendered call-site children of node. A component that renders `{children}`
// more than once has one copy of the slots per placeholder, each with its own
// hydration keys; placeholders beyond the copies reuse the last one, and copies
// with no placeholder are not emitted. It returns the merged output of the
// emitted copies (HTML cleared) and the slots of those copies.
func (e *Emitter) spliceCallSiteChildren(out *SlotOutput, node *irtree.ComponentNode) (SlotOutput, []irtree.SlotNode) {
	const placeholder = "<!--__children__-->"
	copies := [][]irtree.SlotNode{node.CallSiteSlots}
	if len(node.CallSiteCopyStarts) > 0 {
		copies = nil
		prev := 0
		for _, start := range append(append([]int{}, node.CallSiteCopyStarts...), len(node.CallSiteSlots)) {
			copies = append(copies, node.CallSiteSlots[prev:start])
			prev = start
		}
	}
	used := min(max(strings.Count(out.HTML, placeholder)+strings.Count(out.Templates, placeholder), 1), len(copies))
	var merged SlotOutput
	var htmls []string
	var slots []irtree.SlotNode
	for _, c := range copies[:used] {
		o := e.emitSlotsParallel(c)
		htmls = append(htmls, o.HTML)
		o.HTML = ""
		mergeSlotOutput(&merged, o)
		slots = append(slots, c...)
	}
	n := 0
	replace := func(s string) string {
		var b strings.Builder
		for {
			i := strings.Index(s, placeholder)
			if i < 0 {
				break
			}
			b.WriteString(s[:i])
			b.WriteString(htmls[min(n, len(htmls)-1)])
			n++
			s = s[i+len(placeholder):]
		}
		b.WriteString(s)
		return b.String()
	}
	out.HTML = replace(out.HTML)
	out.Templates = replace(out.Templates)
	return merged, slots
}

// emitSSREvaluated - prop-driven components evaluated at build time

func (e *Emitter) emitSSREvaluated(node *irtree.ComponentNode) SlotOutput {
	if node.Fn == nil {
		return SlotOutput{}
	}
	eval := NewSSREval(e.functions)
	eval.SetComponentSources(e.componentSources)
	eval.SetUseIDBase("krate-" + strings.ReplaceAll(string(node.ID), ".", "-"))
	eval.SetUseIDs(node.UseIDs)
	if e.EvalJS != nil {
		eval.SetEvalJS(e.EvalJS)
	}
	eval.basePath = e.BasePath
	if len(e.GoComponents) > 0 {
		collector := e.goCollector
		eval.SetGoComponents(e.GoComponents, func(callID, name, propsJSON string) string {
			return collector.enqueue(callID, name, propsJSON)
		})
	}
	if e.cvaFactories != nil {
		eval.SetCVAFactories(e.cvaFactories)
	}
	if e.contextDefaults != nil {
		eval.SetContextDefaults(e.contextDefaults)
	}
	if len(e.externalIslands) > 0 {
		eval.externalIsland = func(el *ast.JSXElement) (string, bool) {
			if el == nil || el.Opening == nil {
				return "", false
			}
			name := el.Opening.Name
			if i := strings.IndexByte(name, '.'); i >= 0 {
				name = name[:i]
			}
			id, ok := e.externalIslands[externalIslandKey(name, el.Position.Offset)]
			if !ok {
				return "", false
			}
			return `<div data-krate-island="` + id + `" style="display:contents"></div>`, true
		}
	}
	eval.SetContextValues(node.ContextValues)
	eval.SetCodeTheme(e.CodeTheme)
	eval.SetModuleConsts(e.moduleConsts)
	eval.SetModuleRun(e.moduleRun)
	if node.RestProps != nil && node.RestPropsName != "" {
		eval.SetRestProps(map[string]map[string]ast.Expr{node.RestPropsName: node.RestProps})
	}
	if node.SSREvalBindings != nil {
		if node.Fn != nil && len(irtree.RenderMutatedNames(node.Fn.Body)) > 0 {
			eval.IsolateBindings()
		}
		eval.SetLocalNames(node.SSREvalLocals)
		eval.SetBindings(node.SSREvalBindings)
	}
	if e.DevInspect {
		sources := e.componentSources
		eval.devStack = []string{string(node.ID)}
		eval.devMark = func(fn *ast.FnDecl, parent, key, html string) string {
			return MarkDevRoots(html, EncodeDevComponent(DevComponent{
				Key:    key,
				Name:   fn.Name,
				Tier:   devBuildTimeTier(sources[fn.Name]),
				File:   sources[fn.Name],
				Line:   fn.Position.Line,
				Parent: parent,
			}))
		}
	}
	eval.SetCallerValues(node.SSREvalCaller)
	eval.imageLower = e.ImageLowerer
	if e.IconResolver != nil {
		eval.iconEmit = func(name string, attrs []*ast.JSXAttr) (string, bool) {
			return e.IconResolver(name, attrs)
		}
	}
	var sigs []irtree.ComponentSignature
	var out SlotOutput

	// Emit call site JSX children through the pre-built slot tree so that
	// elements with handlers/attr bindings retain their data-k/data-kh
	// hydration markers. SSREval is only used to evaluate the component's own
	// return statement, whose {props.children} placeholder is replaced with
	// this HTML via the "children" binding.
	firstCopy := node.Children
	var extraCopies [][]irtree.SlotNode
	if len(node.ChildCopyStarts) > 0 {
		firstCopy = node.Children[:node.ChildCopyStarts[0]]
		for i, start := range node.ChildCopyStarts {
			end := len(node.Children)
			if i+1 < len(node.ChildCopyStarts) {
				end = node.ChildCopyStarts[i+1]
			}
			extraCopies = append(extraCopies, node.Children[start:end])
		}
	}
	var firstCopyHTML string
	if len(firstCopy) > 0 {
		var childrenHTML strings.Builder
		childrenOut := e.emitSlotsParallel(firstCopy)
		childrenHTML.WriteString(childrenOut.HTML)
		sigs = append(sigs, childrenOut.Signatures...)
		out.Orphans = append(out.Orphans, childrenOut.Orphans...)
		out.HeadHTML += childrenOut.HeadHTML
		out.ScriptHTML += childrenOut.ScriptHTML
		out.StyleHTML += childrenOut.StyleHTML
		out.Templates += childrenOut.Templates
		out.GoRenders = append(out.GoRenders, childrenOut.GoRenders...)
		out.RuntimeChildren = mergeRuntimeChildren(out.RuntimeChildren, childrenOut.RuntimeChildren)
		// Conditional/list slots in call-site children (e.g. {items().map(...)}
		// inside a signal-less wrapper like ToastViewport) reference the
		// CALLER's signals - register an orphan binding so the re-render effect
		// is attached to the signature that owns those signals.
		owner := irtree.SlotID("")
		if len(e.clientStack) > 0 {
			owner = e.clientStack[len(e.clientStack)-1]
		}
		out.Orphans = append(out.Orphans, collectChildrenOrphans(firstCopy, owner)...)
		firstCopyHTML = childrenHTML.String()
		if childrenHTML.Len() > 0 {
			// Children were rendered through the slot pipeline (text escaped,
			// elements hydrated), so they bind as a JSX value injected raw.
			eval.SetChildrenHTML(childrenHTML.String())
			if node.CallSiteChildrenIsString {
				// One text child reaches the component as a string, as in React.
				eval.SetChildrenValue(jsvalue.String(node.CallSiteChildrenText))
			}
			// When the call-site children were fully static text, SSREval also
			// gets the raw text so <SyntaxHighlight> chroma-highlights the
			// original code instead of the rendered HTML.
			if node.CallSiteChildrenText != "" {
				eval.childrenRawText = node.CallSiteChildrenText
			}
		}
	}

	// Interactive client components nested in the component's OWN return JSX
	// (e.g. a signal-less wrapper function returning <DropdownMenu>...) must
	// also be emitted through the tree path so they keep their hydration
	// markers. The hook consumes ReturnSlots in document order as SSREval
	// encounters them. Only CLIENT-tier components are routed through the tree
	// path - signal-less (SSREval'd) children must stay in the parent's eval
	// flow so they inherit the parent's prop bindings (e.g. <SidebarNav
	// items={props.sidebarItems}/> needs `sidebarItems` bound in the parent's
	// SSREval context). Routing them through a fresh emitSSREvaluated loses
	// those bindings and they render empty.
	// Index the component's own return slots by their tag so the hook can
	// match the element SSREval is currently evaluating. Matching by call order
	// alone is wrong: SSREval visits every uppercase child (including
	// signal-less ones that it must evaluate itself), so a preceding signal-less
	// child would otherwise consume a client child's slot and render the wrong
	// component (or drop its hydration).
	//
	// A signal-less child is evaluated inline, so the client components in
	// ITS return JSX are met by this hook too (a wrapper rendering a helper
	// that renders a <Dialog>): its return slots join the queues, in
	// document order.
	returnSlots := map[string][]*irtree.ComponentSlot{}
	own := map[*irtree.ComponentSlot]bool{}
	var indexSlots func([]irtree.SlotNode, int)
	indexSlots = func(nodes []irtree.SlotNode, depth int) {
		for _, child := range nodes {
			slot, ok := child.(*irtree.ComponentSlot)
			if !ok || slot.Component == nil {
				continue
			}
			returnSlots[slot.SlotTag()] = append(returnSlots[slot.SlotTag()], slot)
			own[slot] = depth == 0
			if slot.Component.Tier != irtree.TierClient && slot.Component.IsSSREval && depth < 64 {
				indexSlots(slot.Component.ReturnSlots, depth+1)
			}
		}
	}
	indexSlots(node.ReturnSlots, 0)
	if len(returnSlots) > 0 {
		used := map[string]int{}
		eval.interactiveEmit = func(el *ast.JSXElement) (string, bool) {
			name := el.Opening.Name
			queue := returnSlots[name]
			i := used[name]
			if i >= len(queue) {
				return "", false
			}
			used[name] = i + 1
			slot := queue[i]
			// Signal-less children stay in the parent's SSREval flow so they
			// inherit the parent's prop bindings.
			if slot.Component.Tier != irtree.TierClient {
				return "", false
			}
			slotOut := e.emitComponentSlot(slot)
			// `{props.children}` of this component passed into the client
			// component (`<Box><Box>{props.children}</Box></Box>`) is this
			// component's call-site children.
			if own[slot] {
				const placeholder = "<!--__children__-->"
				slotOut.HTML = strings.ReplaceAll(slotOut.HTML, placeholder, firstCopyHTML)
				slotOut.Templates = strings.ReplaceAll(slotOut.Templates, placeholder, firstCopyHTML)
			}
			sigs = append(sigs, slotOut.Signatures...)
			out.Templates += slotOut.Templates
			out.GoRenders = append(out.GoRenders, slotOut.GoRenders...)
			out.RuntimeChildren = mergeRuntimeChildren(out.RuntimeChildren, slotOut.RuntimeChildren)
			return slotOut.HTML, true
		}
		defer func() { eval.interactiveEmit = nil }()
	}

	// JSX props render after the interactive hook is set, so a client
	// component inside one is emitted through the tree path.
	eval.ResolveJSXProps(node.SSREvalAttrs)

	// Run the component body (locals, if/else returns, loops) and render its
	// return value.
	html := eval.EvalComponentBody(node.Fn)
	html = e.swapRepeatedChildren(html, firstCopyHTML, extraCopies, &out, &sigs)
	e.errs = append(e.errs, eval.Errors()...)
	out.HeadHTML += eval.HeadHTML
	out.ScriptHTML += eval.ScriptHTML
	out.StyleHTML += eval.StyleHTML
	out.HTML = html
	out.Signatures = sigs

	return out
}

// swapRepeatedChildren gives each further occurrence of the rendered first
// copy of the call-site children in html (a component that renders
// `{children}` more than once) the markup of its own copy, which carries its
// own hydration keys. Copies with no matching occurrence are not emitted, so
// they add no client code. Occurrences beyond the copies keep the first copy.
func (e *Emitter) swapRepeatedChildren(html, first string, copies [][]irtree.SlotNode, out *SlotOutput, sigs *[]irtree.ComponentSignature) string {
	if first == "" || len(copies) == 0 {
		return html
	}
	owner := irtree.SlotID("")
	if len(e.clientStack) > 0 {
		owner = e.clientStack[len(e.clientStack)-1]
	}
	var b strings.Builder
	rest := html
	for used := 0; ; used++ {
		i := strings.Index(rest, first)
		if i < 0 {
			break
		}
		b.WriteString(rest[:i])
		rest = rest[i+len(first):]
		if used == 0 || used > len(copies) {
			b.WriteString(first)
			continue
		}
		c := e.emitSlotsParallel(copies[used-1])
		*sigs = append(*sigs, c.Signatures...)
		out.Orphans = append(out.Orphans, c.Orphans...)
		out.Orphans = append(out.Orphans, collectChildrenOrphans(copies[used-1], owner)...)
		out.HeadHTML += c.HeadHTML
		out.ScriptHTML += c.ScriptHTML
		out.StyleHTML += c.StyleHTML
		out.Templates += c.Templates
		out.GoRenders = append(out.GoRenders, c.GoRenders...)
		out.RuntimeChildren = mergeRuntimeChildren(out.RuntimeChildren, c.RuntimeChildren)
		b.WriteString(c.HTML)
	}
	b.WriteString(rest)
	return b.String()
}

// findReturnStmtIn finds the render return of a function body. Early-return
// guards and switch statements are lowered to a conditional chain the same
// way the IR builder lowers them for client components.
func findReturnStmtIn(body []ast.Stmt) *ast.ReturnStmt {
	return irtree.RenderReturn(body)
}

// emitServer - server component SSR

func (e *Emitter) emitServer(node *irtree.ComponentNode) SlotOutput {
	var out SlotOutput
	for _, child := range node.Children {
		mergeSlotOutput(&out, e.emitSlotNode(child))
	}
	// A wrapper renders its call-site children through the placeholder, as in
	// emitStatic; without the splice they are dropped.
	if (strings.Contains(out.HTML, "<!--__children__-->") || strings.Contains(out.Templates, "<!--__children__-->")) && len(node.CallSiteSlots) > 0 {
		callSiteOut, _ := e.spliceCallSiteChildren(&out, node)
		mergeSlotOutput(&out, callSiteOut)
	}
	wrapped := `<div data-krate-server="` + escape.HTMLAttr(node.Name) + `">` + out.HTML + `</div>`
	out.HTML = wrapped
	// The props of the client children it renders are registered by a scope
	// of its own that runs before theirs.
	if len(node.ExtraVars) > 0 {
		sig := irtree.ComponentSignature{
			ComponentID: node.ID,
			Tier:        irtree.TierClient,
			ExtraVars:   node.ExtraVars,
			PropsRegs:   node.PropsRegs,
			Name:        node.Name,
		}
		if len(e.clientStack) > 0 {
			sig.ParentID = e.clientStack[len(e.clientStack)-1]
		}
		out.Signatures = append([]irtree.ComponentSignature{sig}, out.Signatures...)
	}
	return out
}

// emitClient - client component SSR + scoped hydration metadata

func (e *Emitter) emitClient(node *irtree.ComponentNode) SlotOutput {
	var out SlotOutput

	e.clientStack = append(e.clientStack, node.ID)
	defer func() { e.clientStack = e.clientStack[:len(e.clientStack)-1] }()
	errStart := len(e.errs)

	mergeSlotOutput(&out, e.emitSlotsParallel(node.Children))
	ownCount := len(out.Signatures)
	callSiteSlots := node.CallSiteSlots

	// Replace {props.children} placeholder with rendered call site children.
	// This ensures interactive sub-components nested inside signal components
	// retain their data-k/data-kh hydration markers.
	if (strings.Contains(out.HTML, "<!--__children__-->") || strings.Contains(out.Templates, "<!--__children__-->")) && len(node.CallSiteSlots) > 0 {
		callSiteOut, usedSlots := e.spliceCallSiteChildren(&out, node)
		callSiteSlots = usedSlots
		if cond, branch, ok := childrenPlaceholderCond(node.Children); ok {
			claimCond(callSiteOut.Signatures, cond, branch)
		}
		mergeSlotOutput(&out, callSiteOut)
	}
	claimOwnerLinks(out.Signatures, node, ownCount)
	if node.Boundary {
		e.claimBoundaryThrows(node, errStart, &out)
		if len(node.CallSiteSlots) == 0 {
			// A boundary built in its fallback state has no children to splice.
			out.HTML = strings.ReplaceAll(out.HTML, "<!--__children__-->", "")
			out.Templates = strings.ReplaceAll(out.Templates, "<!--__children__-->", "")
		}
	}

	childIDs := collectChildIDs(node.Children)
	slotBindings := collectSlotBindings(node.Children)
	// Dynamic slots in call-site children (e.g. a Toggle's {pressed() ? "On" :
	// "Off"} text) reference the CALLER's signals, not this component's scope,
	// so they're collected as orphans and attached to the owning signature
	// during post-processing in Emit().
	if len(callSiteSlots) > 0 {
		owner := irtree.SlotID("")
		if len(e.clientStack) > 1 {
			owner = e.clientStack[len(e.clientStack)-2]
		}
		for _, b := range collectSlotBindings(callSiteSlots) {
			out.Orphans = append(out.Orphans, orphanBinding{owner: owner, bind: b})
		}
	}
	sig := irtree.ComponentSignature{
		BodyPos:         node.BodyPos,
		ComponentID:     node.ID,
		Tier:            node.Tier,
		Signals:         node.Signals,
		Handlers:        node.Handlers,
		RefBindings:     node.RefBindings,
		Effects:         node.Effects,
		Memos:           node.Memos,
		ExtraVars:       node.ExtraVars,
		PropsRegs:       node.PropsRegs,
		PureDecls:       node.PureDecls,
		PreSignalVars:   node.PreSignalVars,
		FuncPropAliases: node.FuncPropAliases,
		IslandBoot:      node.IslandBoot,
		BodyUses:        node.BodyUses,
		Children:        childIDs,
		SlotBindings:    slotBindings,
		AttrBindings:    node.AttrBindings,
		Name:            node.Name,
		Class:           node.Class,
		Lazy:            node.Lazy,
		Source:          node.Module,
	}
	if node.Lazy && node.LazyLoader == "" {
		sig.LazyName = node.Name
	}
	if len(e.clientStack) > 1 {
		sig.ParentID = e.clientStack[len(e.clientStack)-2]
	}
	out.Signatures = append([]irtree.ComponentSignature{sig}, out.Signatures...)

	return out
}

// emitRuntime - runtime component splice marker

func (e *Emitter) emitRuntime(node *irtree.ComponentNode) SlotOutput {
	id := "region-" + escape.Comment(string(node.ID))
	out := SlotOutput{
		HTML: `<!--region:` + id + `--><!--/region:` + id + `-->`,
	}
	// Runtime Go components are baked as a region; their (static) children are
	// rendered now and passed to the host as the `children` prop per request.
	// The HTML is returned in RuntimeChildren instead of being written into the
	// shared IR, so emit stays pure and safe to run concurrently or twice.
	if node.Runtime == "go" && len(node.Children) > 0 {
		childOut := e.emitSlotsParallel(node.Children)
		if html := childOut.inlineHTML(); html != "" {
			out.RuntimeChildren = map[string]string{"region-" + string(node.ID): html}
		}
	}
	return out
}

// mergeRuntimeChildren merges src into dst, allocating dst when needed.
func mergeRuntimeChildren(dst, src map[string]string) map[string]string {
	if len(src) == 0 {
		return dst
	}
	if dst == nil {
		dst = make(map[string]string, len(src))
	}
	for k, v := range src {
		dst[k] = v
	}
	return dst
}

// emitGoComponentSlot renders an imported Go component's children, records a
// build-time render request, and emits a marker the build replaces with the
// host's HTML.
func (e *Emitter) emitGoComponentSlot(s *irtree.GoComponentSlot) SlotOutput {
	childOut := e.emitSlotsParallel(s.Children)
	id := string(s.ID)
	props := goPropsJSON(s.Props, childOut.inlineHTML())
	return SlotOutput{
		HTML:       "<!--krate-gocomp:" + escape.Comment(id) + "-->",
		Signatures: childOut.Signatures,
		HeadHTML:   childOut.HeadHTML,
		ScriptHTML: childOut.ScriptHTML,
		StyleHTML:  childOut.StyleHTML,
		GoRenders: append(childOut.GoRenders, irtree.GoRenderRequest{
			ID:     id,
			Name:   s.Ref.Func,
			Props:  props,
			CallID: irtree.GoCallID(s.Pos.Line, s.Pos.Col, s.Ref.Func),
		}),
	}
}

// goPropsJSON merges the JSON-encoded attr props with the rendered children
// under the `children` key and returns a JSON object (keys sorted for
// determinism). Prop values are expected to be JSON already; a value that is
// not valid JSON is encoded as a JSON string, so the result is always valid.
func goPropsJSON(props map[string]string, childrenHTML string) string {
	keys := make([]string, 0, len(props))
	for k := range props {
		keys = append(keys, k)
	}
	sort.Strings(keys)
	var b strings.Builder
	b.WriteByte('{')
	first := true
	write := func(k string, v []byte) {
		if !first {
			b.WriteByte(',')
		}
		first = false
		kj, _ := json.Marshal(k)
		b.Write(kj)
		b.WriteByte(':')
		b.Write(v)
	}
	for _, k := range keys {
		if k == "children" && childrenHTML != "" {
			continue
		}
		var compact bytes.Buffer
		if err := json.Compact(&compact, []byte(props[k])); err == nil && compact.Len() > 0 {
			write(k, compact.Bytes())
			continue
		}
		enc, _ := json.Marshal(props[k])
		write(k, enc)
	}
	if childrenHTML != "" {
		enc, _ := json.Marshal(childrenHTML)
		write("children", enc)
	}
	b.WriteByte('}')
	return b.String()
}

// emitMetaSlot - Head/Script/Style content routing
func (e *Emitter) emitMetaSlot(s *irtree.MetaSlot) SlotOutput {
	var out SlotOutput
	head := strings.EqualFold(s.ComponentName, "Head") || s.ComponentName == irtree.HoistMeta
	for _, child := range s.Children {
		co := e.emitSlotNode(child)
		if head && len(co.Signatures) > 0 && inertHeadOutput(co) {
			e.strippedMeta.Store(s, true)
			// <Head> children are routed into the document <head> by
			// walkMetaSlots and never reach the body. A component there whose
			// state nothing reads or changes (no handlers, effects or caller
			// bindings) has nothing to hydrate, so it must not ship JavaScript
			// for markup that is not in the page body. Reactive head content
			// (a title bound to state) keeps its signatures and bindings.
			co = SlotOutput{HeadHTML: co.HeadHTML, ScriptHTML: co.ScriptHTML, StyleHTML: co.StyleHTML}
		}
		mergeSlotOutput(&out, co)
	}
	// <Script>/<Style> keep their body HTML (valid there, and captured
	// separately into Script/Style fields).
	if head {
		out.HTML = ""
	}
	return out
}

// inertHeadOutput reports whether the output of a <Head> child can change
// after the page loads: it has a handler, an effect, a ref, or a binding to a
// caller's signal.
func inertHeadOutput(o SlotOutput) bool {
	if len(o.Orphans) > 0 {
		return false
	}
	for _, sig := range o.Signatures {
		if len(sig.Handlers) > 0 || len(sig.Effects) > 0 || len(sig.RefBindings) > 0 {
			return false
		}
	}
	return true
}

// hydrationAttrRe matches the attributes the emitter adds to elements that
// hydrate (data-k, data-kattr-*, data-kh, ...). Head tags do not hydrate.
var hydrationAttrRe = regexp.MustCompile(`\s+data-k(?:attr-[\w-]+|c|b|h|ns)?="[^"]*"`)

// headTagHTML is the markup of a <Head> child as it goes into the document
// head: hydration markers are removed.
func headTagHTML(s string) string {
	if !strings.Contains(s, "data-k") {
		return s
	}
	return hydrationAttrRe.ReplaceAllString(s, "")
}

// emitSlotNode - type-switch dispatch for SlotNode

func (e *Emitter) emitSlotNode(slot irtree.SlotNode) SlotOutput {
	if slot == nil {
		return SlotOutput{}
	}
	switch s := slot.(type) {
	case *irtree.StaticHTML:
		return e.emitStaticHTML(s)
	case *irtree.TextSlot:
		return e.emitTextSlot(s)
	case *irtree.ExprSlot:
		return e.emitExprSlot(s)
	case *irtree.ConditionalSlot:
		return e.emitConditionalSlot(s)
	case *irtree.ListSlot:
		return e.emitListSlot(s)
	case *irtree.ComponentSlot:
		return e.emitComponentSlot(s)
	case *irtree.GoComponentSlot:
		return e.emitGoComponentSlot(s)
	case *irtree.SuspenseSlot:
		return e.emitSuspenseSlot(s)
	case *irtree.MetaSlot:
		return e.emitMetaSlot(s)
	case *irtree.ChildrenSlot:
		return SlotOutput{HTML: "<!--__children__-->"}
	default:
		// Unknown IR slot node kind - error instead of silently dropping output.
		e.addErr("slot node type %T is not supported", slot)
		return SlotOutput{}
	}
}

// Slot emitters

func (e *Emitter) emitStaticHTML(s *irtree.StaticHTML) SlotOutput {
	return SlotOutput{HTML: s.HTML}
}

// mergeSlotOutput concatenates a child output into an accumulator in document
// order, including hoisted conditional templates and runtime-region children.
func mergeSlotOutput(acc *SlotOutput, out SlotOutput) {
	acc.HTML += out.HTML
	acc.Signatures = append(acc.Signatures, out.Signatures...)
	acc.HeadHTML += out.HeadHTML
	acc.ScriptHTML += out.ScriptHTML
	acc.StyleHTML += out.StyleHTML
	acc.Orphans = append(acc.Orphans, out.Orphans...)
	acc.GoRenders = append(acc.GoRenders, out.GoRenders...)
	acc.Templates += out.Templates
	acc.RuntimeChildren = mergeRuntimeChildren(acc.RuntimeChildren, out.RuntimeChildren)
	acc.BoundaryThrows = append(acc.BoundaryThrows, out.BoundaryThrows...)
}

// emitWorkers bounds the number of emit goroutines running at once across the
// whole process (nested parallel emits included). A slot that cannot get a
// worker slot is emitted inline by the calling goroutine, so nesting can never
// deadlock waiting for a worker.
var emitWorkers = make(chan struct{}, runtime.GOMAXPROCS(0))

// emitSlotsParallel emits sibling slots concurrently using fresh sub-emitters.
// Each sub-emitter carries its own client-stack, orphan list, and meta
// accumulators, so no shared state is ever mutated concurrently (emit never
// writes to the IR). After the goroutines finish the results are merged back
// in document order, keeping output byte-for-byte deterministic. Lists below
// parallelMinChildren are emitted sequentially to avoid goroutine overhead.
func (e *Emitter) emitSlotsParallel(slots []irtree.SlotNode) SlotOutput {
	var merged SlotOutput
	if len(slots) == 0 {
		return merged
	}
	if len(slots) < parallelMinChildren {
		for _, slot := range slots {
			mergeSlotOutput(&merged, e.emitSlotNode(slot))
		}
		return merged
	}

	outputs := make([]SlotOutput, len(slots))
	subErrs := make([][]error, len(slots))
	base := append([]irtree.SlotID{}, e.clientStack...)
	devBase := append([]string{}, e.devStack...)
	emitOne := func(idx int) {
		sub := NewEmitter()
		sub.functions = e.functions
		sub.IconResolver = e.IconResolver
		sub.ImageLowerer = e.ImageLowerer
		sub.EvalJS = e.EvalJS
		sub.BasePath = e.BasePath
		sub.GoComponents = e.GoComponents
		sub.goCollector = e.goCollector
		sub.strippedMeta = e.strippedMeta
		// Propagate build-wide tables so SSREval in this branch folds cva
		// variants and context defaults exactly like the sequential path.
		sub.cvaFactories = e.cvaFactories
		sub.contextDefaults = e.contextDefaults
		sub.moduleConsts = e.moduleConsts
		sub.moduleRun = e.moduleRun
		sub.CodeTheme = e.CodeTheme
		sub.clientStack = append([]irtree.SlotID{}, base...)
		sub.DevInspect = e.DevInspect
		sub.devStack = append([]string{}, devBase...)
		sub.componentSources = e.componentSources
		outputs[idx] = sub.emitSlotNode(slots[idx])
		subErrs[idx] = sub.errs
	}
	var wg sync.WaitGroup
	for i := range slots {
		select {
		case emitWorkers <- struct{}{}:
			wg.Add(1)
			go func(idx int) {
				defer func() {
					<-emitWorkers
					wg.Done()
				}()
				emitOne(idx)
			}(i)
		default:
			emitOne(i)
		}
	}
	wg.Wait()

	for i, out := range outputs {
		mergeSlotOutput(&merged, out)
		// Diagnostics raised in a parallel branch must still fail the build.
		e.errs = append(e.errs, subErrs[i]...)
	}
	return merged
}

// collectChildrenOrphans registers orphan bindings for every dynamic slot kind
// among call-site children of a signal-less component (text, expression,
// conditional, list, and the slots nested in them). These reference the
// CALLER's signals, so the owner is the enclosing client component (or empty
// for the signal-based fallback in findSignatureOwner).
func collectChildrenOrphans(children []irtree.SlotNode, owner irtree.SlotID) []orphanBinding {
	var orphans []orphanBinding
	for _, b := range collectSlotBindings(children) {
		orphans = append(orphans, orphanBinding{owner: owner, bind: b})
	}
	return orphans
}

func (e *Emitter) emitTextSlot(s *irtree.TextSlot) SlotOutput {
	id := string(s.ID)
	initial := s.Initial
	html := slotMarker(id) + escape.Text(initial) + slotEndMarker(id)
	return SlotOutput{HTML: html}
}

func (e *Emitter) emitExprSlot(s *irtree.ExprSlot) SlotOutput {
	id := string(s.ID)
	// ExprSlot initials come from static evaluation of string/template/binary
	// expressions (JSX-producing expressions route to ListSlot/ConditionalSlot),
	// so they are always text and must be HTML-escaped to prevent template
	// literals like `return <h1>x</h1>` from leaking real markup into the page.
	body := escape.Text(s.Initial)
	if s.InitialHTML != "" {
		body = s.InitialHTML
	} else if s.PropJSX != nil {
		if rendered, ok := e.renderPropJSX(s.PropJSX, s.PropScope, s.PropSlots); ok {
			body = rendered
			s.Unresolved = false
		}
	}
	html := slotMarker(id) + body + slotEndMarker(id)
	if s.Unresolved && s.Initial == "" && s.InitialHTML == "" {
		e.unresolved = append(e.unresolved, s)
	}
	return SlotOutput{HTML: html}
}

// unboundSlotWarnings reports the unresolved expression slots that no client
// binding fills in: the page would ship an empty value with no diagnostic.
func (e *Emitter) unboundSlotWarnings(sigs []irtree.ComponentSignature) []diag.Diagnostic {
	if len(e.unresolved) == 0 {
		return nil
	}
	bound := map[irtree.SlotID]bool{}
	for _, sig := range sigs {
		if sig.Tier != irtree.TierClient {
			continue
		}
		for _, b := range sig.SlotBindings {
			if b.ExprJS != "" {
				bound[b.SlotID] = true
			}
		}
	}
	var out []diag.Diagnostic
	seen := map[string]bool{}
	for _, s := range e.unresolved {
		if bound[s.ID] {
			continue
		}
		key := s.File + ":" + itoa(s.Pos.Line) + ":" + itoa(s.Pos.Col)
		if seen[key] {
			continue
		}
		seen[key] = true
		if name := e.blockedModuleRead(s.ExprSource); name != "" {
			// A module value that top-level code changes, which the build could
			// not compute: a build-time page has nowhere to get it at run time.
			d := diag.New(s.File, s.Pos.Line, s.Pos.Col,
				"`{"+s.ExprSource+"}` reads `"+name+"`, "+e.moduleRun.Blocked[name]+"; the page renders it as empty text",
				"make the top-level code plain (an assignment, a loop, or a call to a function of this module), compute the value in one expression, or read it in a component with client state", "")
			e.errs = append(e.errs, d.WithCode(diag.CodeModuleValueUnknown))
			continue
		}
		d := diag.New(s.File, s.Pos.Line, s.Pos.Col,
			"`{"+s.ExprSource+"}` has no value at build time and no client code fills it in: it renders as empty text",
			"compute it from values the build can see, keep it in state or an effect, or make the component interactive", "")
		d.Severity = diag.SeverityWarning
		out = append(out, d.WithCode(diag.CodeSlotUnresolved))
	}
	return out
}

// blockedModuleRead returns a module binding that top-level code leaves unknown
// and that the expression source reads, or "".
func (e *Emitter) blockedModuleRead(src string) string {
	if e.moduleRun == nil || len(e.moduleRun.Blocked) == 0 {
		return ""
	}
	refs := irtree.JSIdentRefs(src)
	best := ""
	for name := range e.moduleRun.Blocked {
		if refs[name] && (best == "" || name < best) {
			best = name
		}
	}
	return best
}

// slotMarker and slotEndMarker render the comment markers that delimit a
// dynamic slot. The id is comment-encoded so it can never close the comment.
func slotMarker(id string) string    { return "<!--k:" + escape.Comment(id) + "-->" }
func slotEndMarker(id string) string { return "<!--/k:" + escape.Comment(id) + "-->" }

// emitConditionalSlot renders a reactive conditional as comment markers around
// the ACTIVE branch only:
//
//	<!--k:ID-->active branch<!--/k:ID-->
//
// No wrapper element is emitted, so a conditional is valid anywhere (inside
// <table>, <tbody>, <tr>, <ul>, <ol>, <select>, <p>) and CSS child selectors
// see the real children. The inactive branch is rendered into a
//
//	<template data-kc="ID" data-kb="c|a">inactive branch</template>
//
// that is hoisted to the end of the page (SlotOutput.Templates), where
// data-kb names the branch it holds (c = consequent, a = alternate). The
// hydration bootstrap binds slots inside template content too, and kbindCond
// swaps the branch nodes between the markers and a detached fragment, so
// handlers and nested bindings of both branches survive toggling.
func (e *Emitter) emitConditionalSlot(s *irtree.ConditionalSlot) SlotOutput {
	if s.Activity {
		return e.emitActivitySlot(s)
	}
	id := string(s.ID)
	var cons, alt SlotOutput
	for _, child := range s.Consequent {
		mergeSlotOutput(&cons, e.emitSlotNode(child))
	}
	for _, child := range s.Alternate {
		mergeSlotOutput(&alt, e.emitSlotNode(child))
	}
	activeHTML, inactiveHTML, held := cons.HTML, alt.HTML, "a"
	if !s.InitialActive {
		activeHTML, inactiveHTML, held = alt.HTML, cons.HTML, "c"
	}
	cons.HTML, alt.HTML = "", ""
	tagCondBranch(cons.Signatures, s.ID, "c", s.InitialActive)
	tagCondBranch(alt.Signatures, s.ID, "a", !s.InitialActive)

	claimCond(cons.Signatures, s.ID, "c")
	claimCond(alt.Signatures, s.ID, "a")

	var out SlotOutput
	mergeSlotOutput(&out, cons)
	mergeSlotOutput(&out, alt)
	out.HTML = slotMarker(id) + activeHTML + slotEndMarker(id)
	tpl := `<template data-kc="` + escape.HTMLAttr(id) + `" data-kb="` + held + `"`
	if s.SVG {
		// Parsed outside an <svg>, template content would get the HTML
		// namespace; the wrapper makes the parser build SVG elements and
		// krateCondSwap unwraps it.
		tpl += ` data-kns="svg"><svg>` + inactiveHTML + `</svg></template>`
	} else {
		tpl += `>` + inactiveHTML + `</template>`
	}
	out.Templates = tpl + out.Templates
	return out
}

// emitActivitySlot renders a React <Activity>: the children are always in the
// page, inside a wrapper that is hidden while the mode is "hidden". The
// components inside are tagged as living in a boundary-style branch, so the
// runtime cleans their effects up when the wrapper hides and sets them up
// again (without remounting) when it shows.
func (e *Emitter) emitActivitySlot(s *irtree.ConditionalSlot) SlotOutput {
	id := string(s.ID)
	var cons SlotOutput
	for _, child := range s.Consequent {
		mergeSlotOutput(&cons, e.emitSlotNode(child))
	}
	display := "contents"
	if !s.InitialActive {
		display = "none"
	}
	html := cons.HTML
	cons.HTML = ""
	tagBoundaryBranch(cons.Signatures, s.ID, "c", s.InitialActive)
	var out SlotOutput
	mergeSlotOutput(&out, cons)
	out.HTML = slotMarker(id) + `<krate-activity style="display:` + display + `">` + html + `</krate-activity>` + slotEndMarker(id)
	return out
}

// bindingTypeOf is the hydration binding type of a conditional slot.
func bindingTypeOf(s *irtree.ConditionalSlot) string {
	if s.Activity {
		return "activity"
	}
	return "conditional"
}

// emitListSlot renders a list as comment markers around its rows:
//
//	<!--k:ID--><!--k:ID:KEY-->row<!--/k:ID:KEY-->...<!--/k:ID-->
//
// KEY is "$" plus the row's key for keyed rows (comment-encoded) or the index,
// so hydration adopts each server-rendered row by key. Comments are valid in
// every content model (<tbody>, <select>, <ul>), so lists work anywhere.
// Signatures and orphan bindings from the rows are tagged with the list ID;
// Emit drops them when the list itself is bound by the list runtime.
func (e *Emitter) emitListSlot(s *irtree.ListSlot) SlotOutput {
	id := string(s.ID)
	var itemsHTML strings.Builder
	var out SlotOutput

	for _, item := range s.Items {
		itemID := id + ":" + item.Key
		itemsHTML.WriteString(slotMarker(itemID))
		for _, child := range item.Contents {
			childOut := e.emitSlotNode(child)
			itemsHTML.WriteString(childOut.HTML)
			childOut.HTML = ""
			if s.Bind != nil {
				for i := range childOut.Signatures {
					childOut.Signatures[i].InLists = append(childOut.Signatures[i].InLists, s.ID)
				}
				for i := range childOut.Orphans {
					childOut.Orphans[i].lists = append(childOut.Orphans[i].lists, s.ID)
				}
			}
			mergeSlotOutput(&out, childOut)
		}
		itemsHTML.WriteString(slotEndMarker(itemID))
	}

	out.HTML = slotMarker(id) + itemsHTML.String() + slotEndMarker(id)
	for i := range out.Signatures {
		if out.Signatures[i].ListSlot == "" {
			out.Signatures[i].ListSlot = s.ID
		}
	}
	return out
}

// tagCondBranch records that the components in sigs render inside one branch
// of conditional slot id (outer conditionals are prepended later, so Conds
// ends up outermost first).
func tagCondBranch(sigs []irtree.ComponentSignature, id irtree.SlotID, branch string, shown bool) {
	for i := range sigs {
		sigs[i].Conds = append([]irtree.CondBranch{{SlotID: id, Branch: branch, InitiallyShown: shown}}, sigs[i].Conds...)
	}
}

func (e *Emitter) emitComponentSlot(s *irtree.ComponentSlot) SlotOutput {
	return e.emitNode(s.Component)
}

// EmitMeta - extract Head/Script/Style content from tree

// EmitMeta walks the tree and extracts Head/Script/Style content,
// routing MetaSlot children to the appropriate EmitResult fields.
func EmitMeta(tree *irtree.ComponentTree, result *EmitResult) {
	if tree == nil || tree.Root == nil {
		return
	}
	walkMetaSlots(tree.Root, result)
}

// walkMetaSlots recursively walks ComponentNode children looking for MetaSlots.
// A component's own-return <Head>/<Script>/<Style> is captured by SSREval while
// the component's return JSX is evaluated (into EmitResult via the emitter's
// headHTML/scriptHTML/styleHTML accumulators). For the page ROOT, node.Children
// ARE that own-return tree, so walking them here would append the same content a
// second time - and, when the root was SSREval'd with injected prop bindings
// (generateStaticParams params, dynamic-route sentinels), with stale
// pre-binding values. Child SSREval nodes keep their own-return tree in
// ReturnSlots, so their Children are CALL-SITE slots, which SSREval does not
// capture - a call-site <Head> passed into a signal-less wrapper must still be
// walked. Non-evaluated nodes are never captured by SSREval, so their own-return
// Children are walked as before.
func walkMetaSlots(node *irtree.ComponentNode, result *EmitResult) {
	if node == nil {
		return
	}
	// Root-like SSREval node: Children are the component's own return, already
	// captured during SSREval. Any SSREval node with a call site has
	// CallSiteChildren set, so this identifies the entry/root node.
	skipOwnReturn := node.IsSSREval && node.CallSiteChildren == nil
	if !skipOwnReturn {
		for _, child := range node.Children {
			if meta, ok := child.(*irtree.MetaSlot); ok {
				var childHTML strings.Builder
				tmp := NewEmitter()
				inert := false
				if result.strippedMeta != nil {
					_, inert = result.strippedMeta.Load(meta)
				}
				for _, c := range meta.Children {
					out := tmp.emitSlotNode(c)
					childHTML.WriteString(out.inlineHTML())
				}
				switch strings.ToLower(meta.ComponentName) {
				case irtree.HoistMeta:
					// Hoisted React 19 metadata; identical elements (the same
					// stylesheet or tag rendered twice) are emitted once.
					html := childHTML.String()
					if inert {
						html = headTagHTML(html)
					}
					if !strings.Contains(result.HeadHTML, html) {
						result.HeadHTML += html
					}
				case "head":
					if inert {
						result.HeadHTML += headTagHTML(childHTML.String())
					} else {
						result.HeadHTML += childHTML.String()
					}
				case "script":
					result.ScriptHTML += childHTML.String()
				case "style":
					result.StyleHTML += childHTML.String()
				}
			}
		}
	}
	for _, child := range node.Children {
		if comp, ok := child.(*irtree.ComponentSlot); ok && comp.Component != nil {
			walkMetaSlots(comp.Component, result)
		}
	}
}

// Helpers

func collectChildIDs(children []irtree.SlotNode) []irtree.SlotID {
	var ids []irtree.SlotID
	for _, child := range children {
		if id := child.GetID(); id != "" {
			ids = append(ids, id)
		}
	}
	return ids
}

// collectSlotBindings walks slot children and collects binding info for
// text slots, expression slots, and conditional slots so the hydrate
// code can generate createEffect calls to connect signals to DOM.
func collectSlotBindings(children []irtree.SlotNode) []irtree.SlotBinding {
	return collectGuardedSlotBindings(children, "")
}

// guardedJS makes expr evaluate only while guard holds: the slots of a
// conditional's inactive branch stay in a template, and their expressions
// (`user.name` under `{user && ...}`) must not run, or fail, until the branch
// is shown. inactive is the value of a guarded-off expression.
func guardedJS(guard, expr, inactive string) string {
	if guard == "" {
		return expr
	}
	return "(" + guard + ")?(" + expr + "):" + inactive
}

// attrInactiveValue is what an attribute binding yields while its guard is
// false: nothing for an attribute (it is removed), an empty string for a
// control property, text or markup, and an empty object for a spread.
func attrInactiveValue(a irtree.AttrBinding) string {
	switch {
	case a.AttrName == irtree.SpreadAttr:
		return "{}"
	case a.AttrName == irtree.TextContentAttr || a.AttrName == irtree.InnerHTMLAttr || isFormPropertyAttr(a.AttrName):
		return "''"
	}
	return "undefined"
}

var (
	jsStringRe   = regexp.MustCompile(`"(?:[^"\\\n]|\\.)*"|'(?:[^'\\\n]|\\.)*'`)
	jsMemberRe   = regexp.MustCompile(`[\w$)\]]\s*\??\.\s*[A-Za-z_$#]|\[|\bnew\b`)
	jsCallArgsRe = regexp.MustCompile(`[\w$]\s*\(\s*[^)\s]`)
)

// jsMayThrow reports whether evaluating code can plausibly throw on a value
// that is not there yet: a property read, an index, `new`, or a call with
// arguments. A bare getter read or comparison (`mode() === 1`) cannot, so
// it needs no guard.
func jsMayThrow(code string) bool {
	code = jsStringRe.ReplaceAllString(code, `""`)
	return jsMemberRe.MatchString(code) || jsCallArgsRe.MatchString(code)
}

// guardedIfRisky is guardedJS for expressions that only need the guard when
// they can throw.
func guardedIfRisky(guard, expr, inactive string) string {
	if !jsMayThrow(expr) {
		return expr
	}
	return guardedJS(guard, expr, inactive)
}

func andJS(a, b string) string {
	if a == "" {
		return "(" + b + ")"
	}
	return a + "&&(" + b + ")"
}

// collectGuardedSlotBindings is collectSlotBindings for slots that render
// only while guard (a JS condition, "" for always) holds.
func collectGuardedSlotBindings(children []irtree.SlotNode, guard string) []irtree.SlotBinding {
	var bindings []irtree.SlotBinding
	for _, child := range children {
		switch s := child.(type) {
		case *irtree.TextSlot:
			bindings = append(bindings, irtree.SlotBinding{
				SlotID:  s.ID,
				Type:    "text",
				ExprJS:  guardedJS(guard, s.Signal.Name+"()", "''"),
				Signals: []string{s.Signal.Name},
			})
		case *irtree.ExprSlot:
			bindings = append(bindings, irtree.SlotBinding{
				SlotID:  s.ID,
				Type:    "expr",
				ExprJS:  guardedJS(guard, s.ExprSource, "''"),
				Signals: s.Signals,
				File:    s.File,
				Pos:     s.Pos,
			})
		case *irtree.ConditionalSlot:
			// A nested test is guarded like any other slot expression: while
			// the outer branch is hidden it reads `false` instead of
			// evaluating (`user.admin` with user null) and runs again once
			// the guard's signals change.
			bindings = append(bindings, irtree.SlotBinding{
				SlotID:  s.ID,
				Type:    bindingTypeOf(s),
				ExprJS:  guardedIfRisky(guard, s.TestJS, "false"),
				Signals: s.Signals,
			})
			// Recurse into both branches so nested slots (text slots, nested
			// conditionals, lists) stay reactive after the conditional toggles.
			// The inactive branch lives in a <template data-kc> whose content
			// the bootstrap also binds, so both branches' nodes exist to bind
			// against. Each branch's bindings run only while it is the one
			// shown.
			if s.Activity {
				// Hidden Activity content stays bound: its state keeps
				// updating the DOM it keeps.
				bindings = append(bindings, collectGuardedSlotBindings(s.Consequent, guard)...)
			} else if s.TestJS != "" {
				bindings = append(bindings, collectGuardedSlotBindings(s.Consequent, andJS(guard, s.TestJS))...)
				bindings = append(bindings, collectGuardedSlotBindings(s.Alternate, andJS(guard, "!("+s.TestJS+")"))...)
			} else {
				bindings = append(bindings, collectGuardedSlotBindings(s.Consequent, guard)...)
				bindings = append(bindings, collectGuardedSlotBindings(s.Alternate, guard)...)
			}
		case *irtree.SuspenseSlot:
			// Content and fallback are ordinary slots; only a boundary that
			// can suspend moves them into templates, which the bootstrap binds.
			bindings = append(bindings, collectGuardedSlotBindings(s.Resolved, guard)...)
			bindings = append(bindings, collectGuardedSlotBindings(s.Fallback, guard)...)
		case *irtree.ListSlot:
			bind := s.Bind
			if bind != nil && guard != "" {
				cp := *bind
				cp.Source = guardedJS(guard, bind.Source, "[]")
				bind = &cp
			}
			bindings = append(bindings, irtree.SlotBinding{
				SlotID:  s.ID,
				Type:    "list",
				ExprJS:  guardedJS(guard, s.ExprSource, "''"),
				Signals: s.Signals,
				List:    bind,
			})
		}
	}
	return bindings
}

// managedLists returns the IDs of list slots that will be bound by the keyed
// list runtime: list bindings with a runtime plan, either declared by a
// signature or carried by an orphan binding that has an owner.
func managedLists(sigs []irtree.ComponentSignature, orphans []orphanBinding) map[irtree.SlotID]bool {
	managed := map[irtree.SlotID]bool{}
	for _, sig := range sigs {
		if sig.Tier != irtree.TierClient {
			continue
		}
		for _, b := range sig.SlotBindings {
			if b.Type == "list" && b.List != nil {
				managed[b.SlotID] = true
			}
		}
	}
	for _, o := range orphans {
		if o.bind.Type == "list" && o.bind.List != nil && findSignatureOwner(sigs, o.owner, o.bind) >= 0 {
			managed[o.bind.SlotID] = true
		}
	}
	return managed
}

func inManagedList(lists []irtree.SlotID, managed map[irtree.SlotID]bool) bool {
	for _, id := range lists {
		if managed[id] {
			return true
		}
	}
	return false
}

// dropManagedElementBindings removes handler, attribute and ref bindings of
// elements inside rows of runtime-bound lists: the row render binds those
// elements itself when it adopts them.
func dropManagedElementBindings(sig *irtree.ComponentSignature, managed map[irtree.SlotID]bool) {
	if len(sig.Handlers) > 0 {
		kept := make([]irtree.HandlerDecl, 0, len(sig.Handlers))
		for _, h := range sig.Handlers {
			if !inManagedList(h.InLists, managed) {
				kept = append(kept, h)
			}
		}
		sig.Handlers = kept
	}
	if len(sig.AttrBindings) > 0 {
		kept := make([]irtree.AttrBinding, 0, len(sig.AttrBindings))
		for _, a := range sig.AttrBindings {
			if !inManagedList(a.InLists, managed) {
				kept = append(kept, a)
			}
		}
		sig.AttrBindings = kept
	}
	if len(sig.RefBindings) > 0 {
		kept := make([]irtree.RefBinding, 0, len(sig.RefBindings))
		for _, r := range sig.RefBindings {
			if !inManagedList(r.InLists, managed) {
				kept = append(kept, r)
			}
		}
		sig.RefBindings = kept
	}
}

func externalIslandKey(local string, offset int) string {
	return local + "@" + strconv.Itoa(offset)
}

// renderPropJSX renders the JSX a caller passed as a prop for the server
// markup of a hydrated component. A value that needs the caller's scope (its
// signals or locals) cannot be rendered here; hydration fills that slot.
func (e *Emitter) renderPropJSX(expr ast.Expr, caller map[string]jsvalue.Value, slots []irtree.SlotNode) (string, bool) {
	eval := NewSSREval(e.functions)
	eval.SetComponentSources(e.componentSources)
	eval.basePath = e.BasePath
	if len(slots) > 0 {
		// A component that holds state renders its initial state from its
		// slot; its hydration is not registered, the client re-creates the
		// prop value into this slot. A second render of the same component
		// has no slot left and is reported as an error by the evaluator.
		used := map[string]int{}
		queue := map[string][]*irtree.ComponentSlot{}
		for _, s := range slots {
			if cs, ok := s.(*irtree.ComponentSlot); ok && cs.Component != nil {
				queue[cs.SlotTag()] = append(queue[cs.SlotTag()], cs)
			}
		}
		eval.interactiveEmit = func(el *ast.JSXElement) (string, bool) {
			q := queue[el.Opening.Name]
			i := used[el.Opening.Name]
			if i >= len(q) {
				return "", false
			}
			used[el.Opening.Name] = i + 1
			return e.emitComponentSlot(q[i]).HTML, true
		}
	}
	eval.SetModuleConsts(e.moduleConsts)
	eval.SetModuleRun(e.moduleRun)
	eval.SetCallerValues(caller)
	html := eval.EvalCallerJSX(expr)
	if len(eval.Errors()) > 0 {
		return "", false
	}
	return html, true
}
