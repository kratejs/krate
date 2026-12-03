package annotator

import (
	"path/filepath"
	"regexp"
	"sort"
	"strings"

	"github.com/kratejs/krate/packages/compiler/ast"
	"github.com/kratejs/krate/packages/compiler/internal/bundler"
	"github.com/kratejs/krate/packages/compiler/internal/config"
	"github.com/kratejs/krate/packages/compiler/internal/diag"
	irtree "github.com/kratejs/krate/packages/compiler/internal/irtree"
	"github.com/kratejs/krate/packages/compiler/internal/jsvalue"
	"github.com/kratejs/krate/packages/compiler/internal/resolver"
	"github.com/kratejs/krate/packages/compiler/internal/sigutil"
)

// Annotate performs static analysis on a parsed program to determine
// component tiers, signal declarations, streaming mode, and used components.
func Annotate(prog *ast.Program, cfg *config.Config, sourceFile string, rawSource string) *irtree.Annotations {
	ann := &irtree.Annotations{
		ComponentTiers:   make(map[string]irtree.ComponentTier),
		SourceFile:       sourceFile,
		Signals:          make(map[string]ast.Expr),
		UsedComponents:   make(map[string]bool),
		Functions:        make(map[string]*ast.FnDecl),
		ComponentSources: make(map[string]string),
		ComponentRaw:     make(map[string]string),
		ClassComponents:  make(map[string]bool),
	}

	// 1. Collect all function declarations
	collectFunctionsWithSource(prog.Body, ann.Functions, ann.ComponentSources, ann.ComponentRaw, sourceFile, rawSource)
	collectMemberComponents(prog.Body, ann.Functions)
	collectHOCComponents(ann, prog.Body, sourceFile, rawSource)
	collectClassComponents(prog.Body, ann.ClassComponents)
	collectClassRejections(prog.Body, ann, sourceFile, rawSource)
	collectLazyComponents(prog.Body, ann, sourceFile, rawSource)

	// 2. Find default export -> entry point
	ann.EntryPoint = FindDefaultExport(prog.Body)

	// 3. Walk used-component graph
	if ann.EntryPoint != "" {
		ann.UsedComponents[ann.EntryPoint] = true
		collectUsedFuncs(ann.Functions, ann.EntryPoint, ann.UsedComponents)
	}

	// 4. Classify each used component's tier
	classifyTiers(ann, cfg)

	// 5. Detect signal declarations
	for _, name := range sortedBoolKeys(ann.UsedComponents) {
		if fn, ok := ann.Functions[name]; ok {
			collectSignalDecls(fn.Body, ann.Signals)
		}
	}

	lowerContextLocals(ann, []ModuleSource{{Program: prog, Path: sourceFile, RawSource: rawSource}})

	// 6. Detect streaming config
	ann.HasStreaming = detectStreamingConfig(prog.Body)

	// 7. Detect <Suspense> usage
	if ann.EntryPoint != "" {
		if fn, ok := ann.Functions[ann.EntryPoint]; ok {
			ann.HasSuspense = detectSuspenseUsage(fn.Body, ann.Functions)
		}
	}

	return ann
}

// classifyTiers determines component tiers based on the priority rules:
// 0. async function components are always TierRuntime (server components)
// 1. Tier decorator on the declaration (@server function Stats() {})
// 1b. Directive in source (@server, @static, @runtime)
// 2. File convention (*.server.tsx, *.static.tsx, *.runtime.tsx)
// 3. Config name lists (serverComponents, runtimeComponents)
// 4. Config directory lists (serverDirs, runtimeDirs)
// 5. Default: TierClient
// Each function is classified using its OWN module's source file and raw text
// (recorded by collectFunctionsWithSource), so a page-level `// @server`
// directive doesn't leak onto imported *.runtime.tsx components.
func classifyTiers(ann *irtree.Annotations, cfg *config.Config) {
	for name := range ann.UsedComponents {
		src := ann.ComponentSources[name]
		raw := ann.ComponentRaw[name]
		ann.ComponentTiers[name] = classifyComponent(name, ann.Functions[name], cfg, src, raw)
		if fn := ann.Functions[name]; fn != nil && !fn.Async && ann.ComponentTiers[name] == irtree.TierClient && bundler.HasUseClientDirective(raw) {
			if ann.UseClient == nil {
				ann.UseClient = make(map[string]bool)
			}
			ann.UseClient[name] = true
		}
	}
}

// classifyComponent determines a single component's tier.
func classifyComponent(name string, fn *ast.FnDecl, cfg *config.Config, sourceFile string, rawSource string) irtree.ComponentTier {
	// 0. An async function component is a server component: it awaits data,
	// so it can only render per request (never at build time or on the client).
	if fn != nil && fn.Async {
		return irtree.TierRuntime
	}

	// 1. Tier decorator on the declaration
	if fn != nil {
		if tier := tierFromName(fn.Tier); tier != irtree.TierUnknown {
			return tier
		}
	}

	// 1b. Directive in source (leading string literal with @annotation)
	if fn != nil {
		if tier := detectDirectiveTier(fn); tier != irtree.TierUnknown {
			return tier
		}
	}

	// 1c. Directive in raw source comments (// @server, // @static, // @runtime)
	if tier := detectDirectiveTierFromSource(rawSource); tier != irtree.TierUnknown {
		return tier
	}

	// 2. File convention
	if tier := detectFileConventionTier(sourceFile); tier != irtree.TierUnknown {
		return tier
	}

	// 3. Config name lists, which use the name as written
	if cfg != nil {
		written := bundler.OriginalName(name)
		for _, n := range cfg.ServerComponents {
			if n == written {
				return irtree.TierServer
			}
		}
		for _, n := range cfg.RuntimeComponents {
			if n == written {
				return irtree.TierRuntime
			}
		}
	}

	// 4. Config directory lists
	if cfg != nil && sourceFile != "" {
		for _, dir := range cfg.ServerDirs {
			if matchesDir(sourceFile, dir) {
				return irtree.TierServer
			}
		}
		for _, dir := range cfg.RuntimeDirs {
			if matchesDir(sourceFile, dir) {
				return irtree.TierRuntime
			}
		}
	}

	// 5. Default: client
	return irtree.TierClient
}

// detectDirectiveTier checks the first statement of a function for a tier directive.
func detectDirectiveTier(fn *ast.FnDecl) irtree.ComponentTier {
	if len(fn.Body) == 0 {
		return irtree.TierUnknown
	}
	exprStmt, ok := fn.Body[0].(*ast.ExprStmt)
	if !ok {
		return irtree.TierUnknown
	}
	lit, ok := exprStmt.Expression.(*ast.Literal)
	if !ok || lit.Kind != ast.StringLit {
		return irtree.TierUnknown
	}
	val := strings.TrimSpace(lit.Value)
	switch {
	case strings.Contains(val, "@static"):
		return irtree.TierStatic
	case strings.Contains(val, "@server"):
		return irtree.TierServer
	case strings.Contains(val, "@runtime"):
		return irtree.TierRuntime
	case strings.Contains(val, "@client"):
		return irtree.TierClient
	}
	return irtree.TierUnknown
}

// tierFromName maps a decorator's tier name to its tier.
func tierFromName(name string) irtree.ComponentTier {
	switch name {
	case "static":
		return irtree.TierStatic
	case "server":
		return irtree.TierServer
	case "runtime":
		return irtree.TierRuntime
	case "client":
		return irtree.TierClient
	}
	return irtree.TierUnknown
}

var directiveCommentRe = regexp.MustCompile(`@(static|server|runtime|client)\b`)

// detectDirectiveTierFromSource checks the comments at the start of a file for
// directives like "// @server". Code is ignored, so an import from an `@server/*`
// alias or a tier decorator does not classify the file.
func detectDirectiveTierFromSource(source string) irtree.ComponentTier {
	if source == "" {
		return irtree.TierUnknown
	}
	check := source
	if len(check) > 200 {
		check = check[:200]
	}
	best := irtree.TierUnknown
	bestRank := len(directiveRank)
	for _, line := range strings.Split(check, "\n") {
		trimmed := strings.TrimSpace(line)
		if !strings.HasPrefix(trimmed, "//") && !strings.HasPrefix(trimmed, "/*") && !strings.HasPrefix(trimmed, "*") {
			continue
		}
		for _, m := range directiveCommentRe.FindAllStringSubmatch(trimmed, -1) {
			if rank := directiveRank[m[1]]; rank < bestRank {
				best, bestRank = tierFromName(m[1]), rank
			}
		}
	}
	return best
}

// directiveRank orders directives when a file names several.
var directiveRank = map[string]int{"static": 0, "server": 1, "runtime": 2, "client": 3}

// detectFileConventionTier checks the source file name for tier conventions.
func detectFileConventionTier(sourceFile string) irtree.ComponentTier {
	base := filepath.Base(sourceFile)
	switch {
	case strings.HasSuffix(base, ".server.tsx") || strings.HasSuffix(base, ".server.ts"):
		return irtree.TierServer
	case strings.HasSuffix(base, ".static.tsx") || strings.HasSuffix(base, ".static.ts"):
		return irtree.TierStatic
	case strings.HasSuffix(base, ".runtime.tsx") || strings.HasSuffix(base, ".runtime.ts"):
		return irtree.TierRuntime
	}
	return irtree.TierUnknown
}

// matchesDir checks if a file path is within a directory.
func matchesDir(filePath, dir string) bool {
	return bundler.PathInDirs(filePath, []string{dir})
}

// detectStreamingConfig checks for `export const config = { streaming: true }`.
func detectStreamingConfig(body []ast.Stmt) bool {
	for _, stmt := range body {
		switch s := stmt.(type) {
		case *ast.ExportStmt:
			if s.Declaration != nil {
				if vStmt, ok := s.Declaration.(*ast.VarStmt); ok {
					for _, decl := range vStmt.Decls {
						if decl.Name == "config" && decl.Init != nil {
							return isStreamingTrue(decl.Init)
						}
					}
				}
			}
		case *ast.VarStmt:
			for _, decl := range s.Decls {
				if decl.Name == "config" && decl.Init != nil {
					return isStreamingTrue(decl.Init)
				}
			}
		}
	}
	return false
}

func isStreamingTrue(expr ast.Expr) bool {
	obj, ok := expr.(*ast.ObjectExpr)
	if !ok {
		return false
	}
	for _, prop := range obj.Properties {
		if prop.Key == "streaming" && !prop.Spread {
			if lit, ok := prop.Value.(*ast.Literal); ok && lit.Kind == ast.BoolLit && lit.Value == "true" {
				return true
			}
		}
	}
	return false
}

// detectSuspenseUsage walks the AST looking for <Suspense> JSX elements.
func detectSuspenseUsage(body []ast.Stmt, functions map[string]*ast.FnDecl) bool {
	for _, stmt := range body {
		switch s := stmt.(type) {
		case *ast.ReturnStmt:
			if s.Value != nil && hasSuspenseInExpr(s.Value) {
				return true
			}
		case *ast.ForStmt:
			if detectSuspenseUsage(s.Body, functions) {
				return true
			}
		case *ast.WhileStmt:
			if detectSuspenseUsage(s.Body, functions) {
				return true
			}
		case *ast.IfStmt:
			if detectSuspenseUsage(s.Consequent, functions) || detectSuspenseUsage(s.Alternate, functions) {
				return true
			}
		case *ast.BlockStmt:
			if detectSuspenseUsage(s.Body, functions) {
				return true
			}
		}
	}
	return false
}

func hasSuspenseInExpr(expr ast.Expr) bool {
	switch e := expr.(type) {
	case *ast.JSXElement:
		if e.Opening.Name == "Suspense" {
			return true
		}
		for _, child := range e.Children {
			switch c := child.(type) {
			case *ast.JSXElementChild:
				if hasSuspenseInExpr(c.Element) {
					return true
				}
			case *ast.JSXExprContainer:
				if hasSuspenseInExpr(c.Expression) {
					return true
				}
			}
		}
	case *ast.JSXFragment:
		for _, child := range e.Children {
			switch c := child.(type) {
			case *ast.JSXElementChild:
				if hasSuspenseInExpr(c.Element) {
					return true
				}
			case *ast.JSXExprContainer:
				if hasSuspenseInExpr(c.Expression) {
					return true
				}
			}
		}
	case *ast.TypeAssertion:
		return hasSuspenseInExpr(e.Expr)
	}
	return false
}

// AST walking helpers (ported from renderer)

// collectFunctionsWithSource walks function bodies recording declarations and,
// when sourcePath/rawSource are non-empty, records the module source each
// function came from so tier classification uses the component's own file.
func collectFunctionsWithSource(body []ast.Stmt, dest map[string]*ast.FnDecl, sources, raws map[string]string, sourcePath, rawSource string) {
	record := func(fn *ast.FnDecl) {
		dest[fn.Name] = fn
		if sources != nil {
			sources[fn.Name] = sourcePath
			raws[fn.Name] = rawSource
		}
	}
	for _, stmt := range body {
		switch s := stmt.(type) {
		case *ast.FnDecl:
			record(s)
		case *ast.ExportStmt:
			if s.Declaration != nil {
				switch decl := s.Declaration.(type) {
				case *ast.FnDecl:
					record(decl)
				case *ast.VarStmt:
					// `export const Live = () => <p/>` - the parser stores the
					// variable statement in ExportStmt.Declaration, so named
					// arrow/function-expression components exported like this
					// get the same treatment as plain FnDecl components.
					recordComponentVarDecls(decl, record)
				case *ast.ClassDecl:
					if fn, ok := synthesizeClassComponent(decl); ok {
						record(fn)
					}
				}
			}
		case *ast.VarStmt:
			recordComponentVarDecls(s, record)
		case *ast.ClassDecl:
			if fn, ok := synthesizeClassComponent(s); ok {
				record(fn)
			}
		case *ast.ForStmt:
			collectFunctionsWithSource(s.Body, dest, sources, raws, sourcePath, rawSource)
		case *ast.WhileStmt:
			collectFunctionsWithSource(s.Body, dest, sources, raws, sourcePath, rawSource)
		case *ast.DoWhileStmt:
			collectFunctionsWithSource(s.Body, dest, sources, raws, sourcePath, rawSource)
		case *ast.SwitchStmt:
			for _, c := range s.Cases {
				collectFunctionsWithSource(c.Body, dest, sources, raws, sourcePath, rawSource)
			}
		case *ast.TryStmt:
			collectFunctionsWithSource(s.Body, dest, sources, raws, sourcePath, rawSource)
			if s.Catch != nil {
				collectFunctionsWithSource(s.Catch.Body, dest, sources, raws, sourcePath, rawSource)
			}
			collectFunctionsWithSource(s.Finally, dest, sources, raws, sourcePath, rawSource)
		case *ast.BlockStmt:
			collectFunctionsWithSource(s.Body, dest, sources, raws, sourcePath, rawSource)
		}
	}
}

// collectMemberComponents registers plain member assignments (`Root.Part =
// PartFn`) so dotted JSX tags like `<Root.Part>` resolve to the assigned
// component - the general mechanism behind namespaced compound APIs.
func collectMemberComponents(body []ast.Stmt, functions map[string]*ast.FnDecl) {
	for _, stmt := range body {
		switch s := stmt.(type) {
		case *ast.ExprStmt:
			assign, ok := s.Expression.(*ast.BinaryExpr)
			if !ok || assign.Op != "=" {
				continue
			}
			member, ok := assign.Left.(*ast.MemberExpr)
			if !ok || member.Computed {
				continue
			}
			obj, ok := member.Object.(*ast.Identifier)
			if !ok {
				continue
			}
			prop, ok := member.Property.(*ast.Identifier)
			if !ok {
				continue
			}
			tag := obj.Name + "." + prop.Name
			if rhs, ok := assign.Right.(*ast.Identifier); ok {
				if fn := functions[rhs.Name]; fn != nil {
					if _, exists := functions[tag]; !exists {
						functions[tag] = fn
					}
				}
			} else if inner := unwrapComponentInit(assign.Right); inner != nil {
				// `Table.Cell = function (props) {...}` or an arrow: the
				// function has no declaration of its own, so give it one.
				if _, exists := functions[tag]; exists {
					continue
				}
				name := inner.Name
				if name == "" {
					name = obj.Name + "$" + prop.Name
				}
				fn := &ast.FnDecl{Name: name, Params: inner.Params, Body: inner.Body, Async: inner.Async}
				functions[tag] = fn
				if _, exists := functions[name]; !exists {
					functions[name] = fn
				}
			}
		case *ast.BlockStmt:
			collectMemberComponents(s.Body, functions)
		case *ast.ForStmt:
			collectMemberComponents(s.Body, functions)
		case *ast.WhileStmt:
			collectMemberComponents(s.Body, functions)
		case *ast.DoWhileStmt:
			collectMemberComponents(s.Body, functions)
		case *ast.IfStmt:
			collectMemberComponents(s.Consequent, functions)
			collectMemberComponents(s.Alternate, functions)
		case *ast.SwitchStmt:
			for _, c := range s.Cases {
				collectMemberComponents(c.Body, functions)
			}
		case *ast.TryStmt:
			collectMemberComponents(s.Body, functions)
			if s.Catch != nil {
				collectMemberComponents(s.Catch.Body, functions)
			}
			collectMemberComponents(s.Finally, functions)
		}
	}
}

// recordComponentVarDecls registers named function-expression/arrow components
// from a variable statement (e.g. `const Live = () => <p/>`). Component names
// start with an uppercase letter, mirroring how JSX resolves identifiers.
func recordComponentVarDecls(stmt *ast.VarStmt, record func(*ast.FnDecl)) {
	for _, decl := range stmt.Decls {
		if len(decl.Name) > 0 && decl.Name[0] >= 'A' && decl.Name[0] <= 'Z' {
			if fn := extractComponentFromVar(decl); fn != nil {
				record(fn)
			}
		}
	}
}

// FindDefaultExport returns the identifier a program's default export resolves
// to: the declared name for `export default function Foo()`, or the local name
// for `export default Foo`. It returns "" when the default export is anonymous
// or unbound.
func FindDefaultExport(body []ast.Stmt) string {
	for _, stmt := range body {
		if exp, ok := stmt.(*ast.ExportStmt); ok && exp.Default {
			if fn, ok := exp.Declaration.(*ast.FnDecl); ok {
				return fn.Name
			}
			// `export default class Page extends Component` (lowered to a
			// function of the same name).
			if class, ok := exp.Declaration.(*ast.ClassDecl); ok && class.Name != "" {
				return class.Name
			}
			if exp.Local != "" {
				return exp.Local
			}
		}
	}
	return ""
}

func collectUsedFuncs(functions map[string]*ast.FnDecl, entry string, used map[string]bool) {
	if entry == "" {
		return
	}
	used[entry] = true
	fn := functions[entry]
	if fn == nil {
		return
	}
	collectComponentRefs(fn.Body, functions, used)
}

func collectComponentRefs(body []ast.Stmt, functions map[string]*ast.FnDecl, used map[string]bool) {
	for _, stmt := range body {
		switch s := stmt.(type) {
		case *ast.ReturnStmt:
			if s.Value != nil {
				collectExprRefs(s.Value, functions, used)
			}
		case *ast.ForStmt:
			collectComponentRefs(s.Body, functions, used)
		case *ast.WhileStmt:
			collectComponentRefs(s.Body, functions, used)
		case *ast.DoWhileStmt:
			collectComponentRefs(s.Body, functions, used)
		case *ast.SwitchStmt:
			for _, c := range s.Cases {
				collectComponentRefs(c.Body, functions, used)
			}
		case *ast.TryStmt:
			collectComponentRefs(s.Body, functions, used)
			if s.Catch != nil {
				collectComponentRefs(s.Catch.Body, functions, used)
			}
			collectComponentRefs(s.Finally, functions, used)
		case *ast.IfStmt:
			collectComponentRefs(s.Consequent, functions, used)
			collectComponentRefs(s.Alternate, functions, used)
		case *ast.BlockStmt:
			collectComponentRefs(s.Body, functions, used)
		}
	}
}

func collectExprRefs(expr ast.Expr, functions map[string]*ast.FnDecl, used map[string]bool) {
	if expr == nil {
		return
	}
	switch e := expr.(type) {
	case *ast.JSXElement:
		name := e.Opening.Name
		if len(name) > 0 && name[0] >= 'A' && name[0] <= 'Z' {
			if _, ok := functions[name]; ok && !used[name] {
				used[name] = true
				if fn := functions[name]; fn != nil {
					collectComponentRefs(fn.Body, functions, used)
				}
			}
		}
		for _, child := range e.Children {
			switch c := child.(type) {
			case *ast.JSXElementChild:
				collectExprRefs(c.Element, functions, used)
			case *ast.JSXFragmentChild:
				collectFragmentRefs(c.Fragment, functions, used)
			}
		}
	case *ast.JSXFragment:
		for _, child := range e.Children {
			switch c := child.(type) {
			case *ast.JSXElementChild:
				collectExprRefs(c.Element, functions, used)
			case *ast.JSXFragmentChild:
				collectFragmentRefs(c.Fragment, functions, used)
			}
		}
	case *ast.TypeAssertion:
		collectExprRefs(e.Expr, functions, used)
	}
}

func collectFragmentRefs(frag *ast.JSXFragment, functions map[string]*ast.FnDecl, used map[string]bool) {
	for _, child := range frag.Children {
		switch c := child.(type) {
		case *ast.JSXElementChild:
			collectExprRefs(c.Element, functions, used)
		case *ast.JSXFragmentChild:
			collectFragmentRefs(c.Fragment, functions, used)
		}
	}
}

// collectSignalDecls walks function bodies to find createSignal /
// createResource calls. Zero-JS CSS primitives (createCSSChoice etc.) are
// compiler-erased, so they are never registered as signals.
func collectSignalDecls(body []ast.Stmt, signals map[string]ast.Expr) {
	for _, d := range sigutil.Find(body, true) {
		if d.CSSKind != sigutil.CSSKindNone {
			continue
		}
		if d.Initial != nil {
			signals[d.Name] = d.Initial
		}
	}
}

// extractComponentFromVar attempts to extract a component function from a variable
// declaration like "const Button = (props) => { ... }"
func extractComponentFromVar(decl *ast.VarDecl) *ast.FnDecl {
	if decl.Init == nil {
		return nil
	}
	innerFn := unwrapComponentInit(decl.Init)
	if innerFn == nil {
		return nil
	}
	return &ast.FnDecl{
		Name:     decl.Name,
		Params:   innerFn.Params,
		Body:     innerFn.Body,
		Async:    innerFn.Async,
		Tier:     decl.Tier,
		Renderer: decl.Renderer,
	}
}

func unwrapComponentInit(expr ast.Expr) *ast.ArrowFn {
	switch e := expr.(type) {
	case *ast.ArrowFn:
		return e
	case *ast.CallExpr:
		if isForwardRefLike(e.Callee) {
			if len(e.Args) >= 1 {
				return unwrapComponentInit(e.Args[0])
			}
			return nil
		}
		// esbuild's `__name(fn, "Name")` wrapper (emitted by compiled libraries
		// such as Radix) is an identity; unwrap it so the component registers.
		if id, ok := e.Callee.(*ast.Identifier); ok && id.Name == "__name" && len(e.Args) >= 1 {
			return unwrapComponentInit(e.Args[0])
		}
	}
	return nil
}

func isForwardRefLike(callee ast.Expr) bool {
	id, ok := callee.(*ast.Identifier)
	if !ok {
		return false
	}
	return id.Name == "forwardRef" || id.Name == "memo"
}

// ModuleSource carries a bundled module's program plus its source file path and
// raw text so imported components can be tier-classified against their own file.
type ModuleSource struct {
	Program   *ast.Program
	Path      string
	RawSource string
	// Resolver resolves this module's imports with the build's tsconfig path
	// aliases. Nil resolves without aliases.
	Resolver *bundler.ImportResolver
}

// resolverOf returns the first import resolver the modules carry; all modules
// of one build share it.
func resolverOf(modules []ModuleSource) *bundler.ImportResolver {
	for _, m := range modules {
		if m.Resolver != nil {
			return m.Resolver
		}
	}
	return nil
}

// ResolverOf is resolverOf for callers outside the package.
func ResolverOf(modules []ModuleSource) *bundler.ImportResolver { return resolverOf(modules) }

// MergeModuleFunctions collects function declarations from additional bundled modules
// and merges them into the annotations. Imported components (e.g. DocsLayout, SidebarNav)
// live in separate bundled modules that the entry module's AST doesn't contain.
// Each module's own source path/raw text is recorded so tier classification for
// imported components uses their own file conventions (e.g. *.runtime.tsx).
func MergeModuleFunctions(ann *irtree.Annotations, modules []ModuleSource) {
	for _, mod := range modules {
		if mod.Program != nil {
			collectFunctionsWithSource(mod.Program.Body, ann.Functions, ann.ComponentSources, ann.ComponentRaw, mod.Path, mod.RawSource)
			if ann.ClassComponents == nil {
				ann.ClassComponents = make(map[string]bool)
			}
			collectClassComponents(mod.Program.Body, ann.ClassComponents)
			collectClassRejections(mod.Program.Body, ann, mod.Path, mod.RawSource)
			collectLazyComponents(mod.Program.Body, ann, mod.Path, mod.RawSource)
			// Merge module-level cva factories so variant calls in the entry
			// module can fold against factories defined in imported modules.
			if ann.CVAFactories == nil {
				ann.CVAFactories = make(map[string]*irtree.CVASpec)
			}
			for name, spec := range irtree.CollectCVAFactories(mod.Program) {
				if _, exists := ann.CVAFactories[name]; !exists {
					ann.CVAFactories[name] = spec
				}
			}
			// Merge context defaults so `X.useContext()` in the entry module can
			// fold against `createContext` bindings from imported modules.
			if ann.ContextDefaults == nil {
				ann.ContextDefaults = make(map[string]jsvalue.Value)
			}
			for name, def := range irtree.CollectContextDefaults(mod.Program) {
				if _, exists := ann.ContextDefaults[name]; !exists {
					ann.ContextDefaults[name] = def
				}
			}
		}
	}
	// Member assignments (`AlertDialog.Title = DialogTitle`) can name a
	// function of a module that comes later in bundle order (a barrel listing
	// the borrowing module first), so they are read once every module's
	// functions are known.
	for _, mod := range modules {
		if mod.Program != nil {
			collectMemberComponents(mod.Program.Body, ann.Functions)
		}
	}
	// Re-walk used components to pick up newly discovered functions. The used
	// map is reset first: the initial walk ran before imported modules were
	// merged, so its `!used[name]` guard would otherwise prevent re-entering
	// already-used components whose bodies reference the newly merged ones
	// (e.g. a page-local component rendering an imported <Badge/>).
	if ann.EntryPoint != "" {
		ann.UsedComponents = map[string]bool{}
		collectUsedFuncs(ann.Functions, ann.EntryPoint, ann.UsedComponents)
	}
	// Collect signal declarations for any newly discovered components so the
	// annotation signal map is complete for imported modules too.
	for _, name := range sortedBoolKeys(ann.UsedComponents) {
		if fn, ok := ann.Functions[name]; ok {
			collectSignalDecls(fn.Body, ann.Signals)
		}
	}
}

func sortedBoolKeys(m map[string]bool) []string {
	out := make([]string, 0, len(m))
	for k := range m {
		out = append(out, k)
	}
	sort.Strings(out)
	return out
}

// MergeImportAliases makes imported components resolvable under their local
// binding names. Bundled modules' function declarations are merged into one map
// keyed by declared name, so without aliasing a renamed import - e.g.
// `import FooLayout from "./theme/layout"` where the theme declares
// `export default function NightLayout` - renders nothing: `<FooLayout>` has no
// matching entry. Aliasing each import local to the function it actually
// resolves to fixes that, so page/theme authors can name exports freely.
// entry is the page's own module (its imports are the ones that matter most).
func MergeImportAliases(ann *irtree.Annotations, modules []ModuleSource, entry ModuleSource) {
	if entry.Program != nil {
		modules = append(modules, entry)
	}
	markLazyDefaults(ann, modules)
	lowerContextUses(ann, modules)
	lowerContextLocals(ann, modules)
	collectCrossModuleHOCs(ann, modules)
	aliases := BuildImportAliases(modules)
	aliasLocals := make([]string, 0, len(aliases))
	for local := range aliases {
		aliasLocals = append(aliasLocals, local)
	}
	sort.Strings(aliasLocals)
	members := map[string][]string{} // declared root -> its member tags
	for name := range ann.Functions {
		if root, _, ok := strings.Cut(name, "."); ok {
			members[root] = append(members[root], name)
		}
	}
	alias := func(local, declared string) {
		fn := ann.Functions[declared]
		if fn == nil {
			return
		}
		if _, exists := ann.Functions[local]; exists {
			return
		}
		ann.Functions[local] = fn
		// The alias is classified against the file that declares the
		// component, not an empty source.
		if src, ok := ann.ComponentSources[declared]; ok && ann.ComponentSources[local] == "" {
			ann.ComponentSources[local] = src
			ann.ComponentRaw[local] = ann.ComponentRaw[declared]
		}
	}
	for _, local := range aliasLocals {
		declared := aliases[local]
		alias(local, declared)
		// `import { Tabs as T }` then <T.List>, or `import * as K` then
		// <K.Tabs.List>: the parts assigned to the declared root
		// (`Tabs.List = TabsList`) answer to the alias too.
		if strings.Contains(declared, ".") {
			continue
		}
		parts := members[declared]
		sort.Strings(parts)
		for _, member := range parts {
			alias(local+strings.TrimPrefix(member, declared), member)
		}
	}
	// Re-walk used components so aliased references from the entry are
	// classified and their signals collected, then reclassify tiers for them.
	if ann.EntryPoint != "" {
		ann.UsedComponents = map[string]bool{}
		collectUsedFuncs(ann.Functions, ann.EntryPoint, ann.UsedComponents)
	}
	for _, name := range sortedBoolKeys(ann.UsedComponents) {
		if fn, ok := ann.Functions[name]; ok {
			collectSignalDecls(fn.Body, ann.Signals)
		}
	}
}

// BuildImportAliases returns a map from import local binding to the declared
// function name it resolves to across the given modules. Default imports map to
// their module's default export; named imports map to the exported name (which
// equals the declared name for function declarations). Unresolvable bindings
// (namespace imports, re-exports, non-function exports) are skipped.
func BuildImportAliases(modules []ModuleSource) map[string]string {
	byPath := make(map[string]*ast.Program)
	for _, m := range modules {
		if m.Program != nil && m.Path != "" {
			byPath[m.Path] = m.Program
		}
	}
	res := resolverOf(modules)
	aliases := make(map[string]string)
	for _, m := range modules {
		if m.Program == nil || m.Path == "" {
			continue
		}
		// Bindings inside a compiled package are private to its module, and
		// the aliases are keyed by bare name for the whole build: a package
		// that does `import * as Dialog from "./dialog"` must not make
		// `Dialog.Root` resolve to the project's own `function Dialog`.
		if resolver.IsCompiledDependency(m.Path) {
			continue
		}
		for _, stmt := range m.Program.Body {
			// Namespace re-export (`export * as Card from './card'`): address
			// every function of the target module as `Card.<Name>`.
			if exp, ok := stmt.(*ast.ExportStmt); ok && exp.Namespace != "" && exp.ReexportSource != "" {
				target := res.Resolve(m.Path, strings.Trim(exp.ReexportSource, "\"'"))
				if tprog := byPath[target]; tprog != nil {
					addNamespaceExports(aliases, exp.Namespace, res, target, byPath, map[string]bool{})
				}
				continue
			}
			imp, ok := stmt.(*ast.ImportStmt)
			if !ok || imp.Source == "" {
				continue
			}
			target := res.Resolve(m.Path, strings.Trim(imp.Source, "\"'"))
			tprog := byPath[target]
			if tprog == nil {
				continue
			}
			// An import from a compiled package is that package's component,
			// never the same-named function of the project (`Dialog as
			// DialogPrimitive` from "radix-ui" next to `function Dialog`).
			// Such components render as islands, not through this table.
			if resolver.IsCompiledDependency(target) {
				continue
			}
			if imp.Default != "" {
				if name := resolveExportedName(res, target, "default", byPath, 0); name != "" {
					aliases[imp.Default] = name
				}
			}
			for _, n := range imp.Named {
				if n.Local != "" && n.Remote != "" {
					// Follow `export { X } from` / `export { default as X }
					// from` barrels to the module that declares the function.
					if name := resolveExportedName(res, target, n.Remote, byPath, 0); name != "" {
						if name != n.Local {
							aliases[n.Local] = name
						}
					} else if n.Local != n.Remote {
						aliases[n.Local] = n.Remote
					}
				}
				// The target module may re-export a namespace under this name
				// (`export * as Card from './card'`), so `import { Card }` then
				// `<Card.Root>` resolves to the deeper module's `Root`. Expand
				// the named import into namespace aliases keyed by the LOCAL
				// binding so the import site's dotted tag resolves.
				if nsPath, ok := namespaceReexportPath(res, tprog.Body, n.Remote, target, byPath); ok {
					addNamespaceExports(aliases, n.Local, res, nsPath, byPath, map[string]bool{})
				}
			}
			// Namespace import (`import * as Card from './card'`): every
			// function exported by the target module becomes addressable as
			// `Card.<Name>`, so dotted JSX tags like `<Card.Root>` resolve to
			// the declared `Root` function.
			if imp.Namespace != "" {
				addNamespaceExports(aliases, imp.Namespace, res, target, byPath, map[string]bool{})
			}
		}
	}
	return aliases
}

// ResolveImportedName returns the declared name that exportName of the module
// source (imported from the module at fromPath) refers to, following barrel
// re-exports and aliases such as lucide-react's `CircleIcon` for `Circle`.
// Empty when it cannot be determined statically.
func ResolveImportedName(modules []ModuleSource, fromPath, source, exportName string) string {
	res := resolverOf(modules)
	if res == nil {
		return ""
	}
	byPath := make(map[string]*ast.Program, len(modules))
	for _, m := range modules {
		if m.Program != nil && m.Path != "" {
			byPath[m.Path] = m.Program
		}
	}
	return resolveExportedName(res, res.Resolve(fromPath, source), exportName, byPath, 0)
}

// resolveExportedName returns the declared name that exportName of the module
// at path refers to, following named and star re-exports through barrel files.
// Empty when it cannot be determined statically.
func resolveExportedName(res *bundler.ImportResolver, path, exportName string, byPath map[string]*ast.Program, depth int) string {
	prog := byPath[path]
	if prog == nil || depth > 16 {
		return ""
	}
	if exportName == "default" {
		if name := FindDefaultExport(prog.Body); name != "" {
			return name
		}
	}
	resolveSource := func(src string) string {
		return res.Resolve(path, strings.Trim(src, "\"'"))
	}
	for _, stmt := range prog.Body {
		exp, ok := stmt.(*ast.ExportStmt)
		if !ok {
			continue
		}
		if exp.ReexportSource != "" {
			for _, n := range exp.ReexportNamed {
				if n.Remote == exportName {
					return resolveExportedName(res, resolveSource(exp.ReexportSource), n.Local, byPath, depth+1)
				}
			}
			continue
		}
		if exp.Default {
			continue
		}
		// The bundler may have moved an export to a private name
		// (bundler.OriginalName) behind a barrel that still asks for the
		// written one.
		for _, n := range exp.Named {
			if n.Remote == exportName || bundler.OriginalName(n.Remote) == exportName {
				return n.Local
			}
		}
		switch d := exp.Declaration.(type) {
		case *ast.FnDecl:
			if bundler.OriginalName(d.Name) == exportName {
				return d.Name
			}
		case *ast.ClassDecl:
			if bundler.OriginalName(d.Name) == exportName {
				return d.Name
			}
		case *ast.VarStmt:
			for _, decl := range d.Decls {
				if bundler.OriginalName(decl.Name) == exportName {
					return decl.Name
				}
			}
		}
	}
	if exportName == "default" {
		return ""
	}
	for _, stmt := range prog.Body {
		if exp, ok := stmt.(*ast.ExportStmt); ok && exp.StarReexport && exp.ReexportSource != "" {
			if name := resolveExportedName(res, resolveSource(exp.ReexportSource), exportName, byPath, depth+1); name != "" {
				return name
			}
		}
	}
	return ""
}

// namespaceReexportPath returns the path of the module that `exportName` in
// the module at modulePath re-exports as a namespace (`export * as exportName
// from '...'`). This lets a named import of that binding expand into dotted
// aliases.
func namespaceReexportPath(res *bundler.ImportResolver, body []ast.Stmt, exportName, modulePath string, byPath map[string]*ast.Program) (string, bool) {
	for _, stmt := range body {
		exp, ok := stmt.(*ast.ExportStmt)
		if !ok || exp.Namespace != exportName || exp.ReexportSource == "" {
			continue
		}
		target := res.Resolve(modulePath, strings.Trim(exp.ReexportSource, "\"'"))
		if byPath[target] != nil {
			return target, true
		}
	}
	return "", false
}

// addNamespaceExports maps `ns.<Export>` to the declared function for every
// export of the module at path: its own declarations and renames, then the
// named and star re-exports of barrel files, followed to the modules that
// declare them. `export * as sub from` adds `ns.sub.<Export>`.
func addNamespaceExports(aliases map[string]string, ns string, res *bundler.ImportResolver, path string, byPath map[string]*ast.Program, seen map[string]bool) {
	prog := byPath[path]
	if prog == nil || seen[path] {
		return
	}
	seen[path] = true
	addNamespaceAliases(aliases, ns, prog.Body)
	for _, stmt := range prog.Body {
		exp, ok := stmt.(*ast.ExportStmt)
		if !ok || exp.ReexportSource == "" {
			continue
		}
		target := res.Resolve(path, strings.Trim(exp.ReexportSource, "\"'"))
		switch {
		case exp.Namespace != "":
			addNamespaceExports(aliases, ns+"."+exp.Namespace, res, target, byPath, map[string]bool{})
		case exp.StarReexport:
			addNamespaceExports(aliases, ns, res, target, byPath, seen)
		default:
			for _, n := range exp.ReexportNamed {
				if n.Remote == "" || n.Remote == "default" {
					continue
				}
				if name := resolveExportedName(res, path, n.Remote, byPath, 0); name != "" {
					aliases[ns+"."+n.Remote] = name
				}
			}
		}
	}
}

// addNamespaceAliases maps `ns.<Fn>` to the declared function name for every
// function declaration in a module body, so dotted JSX tags resolve. It also
// follows simple aliases (`var Root2 = Popover`) and named export renames
// (`export { Root2 as Root }`), which is how compiled libraries expose their
// public compound components. A member is keyed by its written name when the
// bundler moved it to a private one (bundler.OriginalName).
func addNamespaceAliases(aliases map[string]string, ns string, body []ast.Stmt) {
	varAlias := map[string]string{}
	declareVar := func(v *ast.VarStmt) {
		for _, decl := range v.Decls {
			if decl.Name == "" {
				continue
			}
			if id, ok := decl.Init.(*ast.Identifier); ok {
				varAlias[decl.Name] = id.Name
				continue
			}
			aliases[ns+"."+bundler.OriginalName(decl.Name)] = decl.Name
		}
	}
	for _, stmt := range body {
		switch d := stmt.(type) {
		case *ast.FnDecl:
			if d.Name != "" {
				aliases[ns+"."+bundler.OriginalName(d.Name)] = d.Name
			}
		case *ast.VarStmt:
			declareVar(d)
		case *ast.ExportStmt:
			if d2, ok := d.Declaration.(*ast.FnDecl); ok && d2.Name != "" {
				aliases[ns+"."+bundler.OriginalName(d2.Name)] = d2.Name
			}
			if v, ok := d.Declaration.(*ast.VarStmt); ok {
				declareVar(v)
			}
		}
	}
	for _, stmt := range body {
		d, ok := stmt.(*ast.ExportStmt)
		if !ok {
			continue
		}
		for _, n := range d.Named {
			target := n.Local
			if t, ok := varAlias[target]; ok {
				target = t
			}
			aliases[ns+"."+bundler.OriginalName(n.Remote)] = target
		}
	}
}

// collectClassComponents records class declarations that extend Component or
// PureComponent, so the builder can emit a specific class-component diagnostic
// instead of a generic "unresolved component".
func collectClassComponents(body []ast.Stmt, dest map[string]bool) {
	for _, stmt := range body {
		var class *ast.ClassDecl
		switch s := stmt.(type) {
		case *ast.ClassDecl:
			class = s
		case *ast.ExportStmt:
			if c, ok := s.Declaration.(*ast.ClassDecl); ok {
				class = c
			}
		}
		if class == nil || class.Name == "" || !isReactClassBase(class.SuperClass) {
			continue
		}
		dest[class.Name] = true
	}
}

func isReactClassBase(super ast.Expr) bool {
	switch s := super.(type) {
	case *ast.Identifier:
		return s.Name == "Component" || s.Name == "PureComponent"
	case *ast.MemberExpr:
		if prop, ok := s.Property.(*ast.Identifier); ok {
			return prop.Name == "Component" || prop.Name == "PureComponent"
		}
	}
	return false
}

// ReclassifyTiers re-runs tier classification for all used components.
// Call after MergeModuleFunctions so newly discovered components get classified
// against their own module sources.
func ReclassifyTiers(ann *irtree.Annotations, cfg *config.Config) {
	classifyTiers(ann, cfg)
}

// collectHOCComponents registers `const Wrapped = withX(Base)` bindings whose
// factory is a simple higher-order component as component functions (see
// irtree.InstantiateHOC). Factories are looked up in the same module; see
// collectCrossModuleHOCs for factories declared elsewhere.
func collectHOCComponents(ann *irtree.Annotations, body []ast.Stmt, sourcePath, rawSource string) {
	factories := map[string]irtree.HOCFactory{}
	collectHOCFactories(body, factories)
	instantiateHOCComponents(ann, body, factories, sourcePath, rawSource)
}

// collectCrossModuleHOCs resolves higher-order component applications whose
// factory lives in another bundled module (`import { withX } from "./hoc"`).
func collectCrossModuleHOCs(ann *irtree.Annotations, modules []ModuleSource) {
	factories := map[string]irtree.HOCFactory{}
	for _, m := range modules {
		if m.Program != nil {
			collectHOCFactories(m.Program.Body, factories)
		}
	}
	if len(factories) == 0 {
		return
	}
	for _, m := range modules {
		if m.Program != nil {
			instantiateHOCComponents(ann, m.Program.Body, factories, m.Path, m.RawSource)
		}
	}
}

func collectHOCFactories(body []ast.Stmt, factories map[string]irtree.HOCFactory) {
	for _, stmt := range body {
		if exp, ok := stmt.(*ast.ExportStmt); ok && exp.Declaration != nil {
			stmt = exp.Declaration
		}
		switch s := stmt.(type) {
		case *ast.FnDecl:
			factories[s.Name] = irtree.HOCFactory{Params: s.Params, Body: s.Body}
		case *ast.VarStmt:
			for _, d := range s.Decls {
				if d == nil || d.Name == "" {
					continue
				}
				if arrow, ok := d.Init.(*ast.ArrowFn); ok {
					body := arrow.Body
					if arrow.Expression && len(body) == 1 {
						if es, ok := body[0].(*ast.ExprStmt); ok {
							body = []ast.Stmt{&ast.ReturnStmt{Value: es.Expression}}
						}
					}
					factories[d.Name] = irtree.HOCFactory{Params: arrow.Params, Body: body}
				}
			}
		}
	}
}

func instantiateHOCComponents(ann *irtree.Annotations, body []ast.Stmt, factories map[string]irtree.HOCFactory, sourcePath, rawSource string) {
	functions := ann.Functions
	for _, stmt := range body {
		if exp, ok := stmt.(*ast.ExportStmt); ok && exp.Declaration != nil {
			stmt = exp.Declaration
		}
		vs, ok := stmt.(*ast.VarStmt)
		if !ok {
			continue
		}
		for _, d := range vs.Decls {
			if d == nil || len(d.Name) == 0 || d.Name[0] < 'A' || d.Name[0] > 'Z' || functions[d.Name] != nil {
				continue
			}
			// memo(withX(Inner)) is the HOC application inside the wrappers.
			init := d.Init
			for {
				outer, isCall := init.(*ast.CallExpr)
				if !isCall || len(outer.Args) == 0 {
					break
				}
				id, isID := outer.Callee.(*ast.Identifier)
				if !isID || (id.Name != "memo" && id.Name != "forwardRef") {
					break
				}
				init = outer.Args[0]
			}
			call, ok := init.(*ast.CallExpr)
			if !ok {
				continue
			}
			callee, ok := call.Callee.(*ast.Identifier)
			if !ok || reactWrapperCallee(callee.Name) {
				continue
			}
			fail := func(reason string) {
				if ann.UnresolvedHOCs == nil {
					ann.UnresolvedHOCs = map[string]diag.Diagnostic{}
				}
				pos := vs.Position
				ann.UnresolvedHOCs[d.Name] = diag.New(sourcePath, pos.Line, pos.Col,
					d.Name+" is "+callee.Name+"(...), a higher-order component that cannot be resolved at build time: "+reason,
					"declare "+callee.Name+" in the project as a function that returns one component function, `function "+callee.Name+"(C) { return function Wrapped(props) { ... <C {...props} /> } }`, or write the wrapped component out by hand",
					lineOf(rawSource, pos.Line)).WithCode(diag.CodeHOCUnresolved)
			}
			factory, ok := factories[callee.Name]
			if !ok {
				fail(callee.Name + " is not a function declared in the project's source (is it imported from a package?)")
				continue
			}
			fn := irtree.InstantiateHOC(d.Name, factory, call.Args)
			if fn == nil {
				fail(callee.Name + " is not a simple wrapper (its body must only declare and return one component function, with plain parameters)")
				continue
			}
			fn.Tier = d.Tier
			fn.Renderer = fn.Renderer || d.Renderer
			functions[d.Name] = fn
			delete(ann.UnresolvedHOCs, d.Name)
			if ann.ComponentSources != nil && sourcePath != "" {
				ann.ComponentSources[d.Name] = sourcePath
				ann.ComponentRaw[d.Name] = rawSource
			}
		}
	}
}

// reactWrapperCallee reports calls that wrap a component without creating a
// new one, which other passes handle.
func reactWrapperCallee(name string) bool {
	switch name {
	case "memo", "forwardRef", "lazy", "createContext", "__name":
		return true
	}
	return false
}
