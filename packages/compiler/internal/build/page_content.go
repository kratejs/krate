package build

import (
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"strings"

	"github.com/kratejs/krate/packages/compiler/ast"
	"github.com/kratejs/krate/packages/compiler/internal/annotator"
	"github.com/kratejs/krate/packages/compiler/internal/bundler"
	"github.com/kratejs/krate/packages/compiler/internal/content"
)

// Each build discovers, renders and validates content before consulting the
// page cache. The module digest binds that snapshot to the actual file read
// by the bundler. All other caches still use the full collection hash.
type pageContentIndex struct {
	moduleDigest string
	byName       map[string]collectionDigests
}

type collectionDigests struct {
	membership, metadata string
	entries              map[string]string
}

func newCollectionDigests(entries []content.Entry) collectionDigests {
	membership, metadata := sha256.New(), sha256.New()
	for _, e := range entries {
		membership.Write([]byte(e.Slug))
		membership.Write([]byte{0})
		membership.Write([]byte(e.Path))
		membership.Write([]byte{0})
		e.Body, e.HTML = "", ""
		data, err := json.Marshal(e)
		if err != nil {
			return collectionDigests{}
		}
		metadata.Write(data)
	}
	return collectionDigests{
		membership: hex.EncodeToString(membership.Sum(nil)),
		metadata:   hex.EncodeToString(metadata.Sum(nil)),
		entries:    make(map[string]string, len(entries)),
	}
}

// nil means unknown reads (the original, full fingerprint). An empty scope
// means a static page with no collection reads. Slug projection observes the
// membership, a listing also sees metadata, a lookup sees the whole entry.
type pageContentScope struct {
	Collection string
	Membership bool
	Metadata   bool
	Slug       string
	// Other collections can contribute one proven literal lookup each.
	Related map[string]string `json:",omitempty"`
}

func (b *Builder) pageKey(page string, deps []string, scope *pageContentScope) (string, []string, []string, bool) {
	c := b.diskCache
	route := b.routeSignature(page)
	if scope == nil {
		return c.computeKey(deps, route)
	}
	parts := []string{"page-content", scope.Collection}
	if scope.Collection != "" {
		col := b.contentIndex.byName[scope.Collection]
		if col.entries == nil {
			return "", nil, nil, false
		}
		if scope.Metadata {
			parts = append(parts, "metadata", col.metadata)
		} else if scope.Membership {
			parts = append(parts, "membership", col.membership)
		}
		if scope.Slug != "" {
			digest := col.entries[scope.Slug]
			if digest == "" {
				return "", nil, nil, false
			}
			parts = append(parts, "entry", digest)
		}
	}
	if len(scope.Related) > 0 {
		// JSON sorts map keys, so cached scopes replay in a stable order.
		related := make(map[string]string, len(scope.Related))
		for name, slug := range scope.Related {
			digest := b.contentIndex.byName[name].entries[slug]
			if digest == "" {
				return "", nil, nil, false
			}
			related[name] = digest
		}
		data, _ := json.Marshal(related)
		parts = append(parts, "related", string(data))
	}
	encoded, _ := json.Marshal(parts)
	return c.computeKeyWith(deps, route, c.fingerprintFor(string(encoded)), b.contentModulePath(), b.contentIndex.moduleDigest)
}

// Only the entry can consume the generated module. Layouts supply their own
// dependency lists and must not have added a second copy. Other consumers,
// loading fallbacks and code shipped to another runtime keep the full key.
func (b *Builder) canProjectContent(page string, r *PageResult, extra diskPageExtras, bundle *bundler.Bundle, deps []string) bool {
	if r.Mode != RenderSSG || r.ServerPage || r.HasJS || r.HydrationJS != "" || r.IsDynamicTemplate || r.IsErrorPage ||
		r.ServerActions || r.Prerender || len(r.Regions) > 0 || len(r.MetadataSegments) > 0 ||
		len(r.ClientBoundaries) > 0 || len(r.ComposedLayouts) > 0 || len(extra.chunkBoundaries) > 0 ||
		len(extra.lazyFiles) > 0 || len(bundle.WorkerFiles) > 0 || len(bundle.DynImportFiles) > 0 ||
		extra.islandLoader || findLoading(page, b.Cfg.PagesDir) != "" {
		return false
	}
	module := b.contentModulePath()
	copies := 0
	for _, p := range deps {
		if p == module {
			copies++
		}
	}
	if extra.scope.Collection == "" {
		return copies == 0
	}
	return copies == 1
}

// A layout or helper may call getCollection even without an explicit import.
// Check the same bytes used for the key, before publishing a scoped entry.
func (c *buildDiskCache) independentContentInputs(page, module string, paths, hashes []string) bool {
	c.mu.Lock()
	defer c.mu.Unlock()
	for i, p := range paths {
		if p == page || p == module {
			continue
		}
		file, ok := c.memo[p]
		if !ok || file.hash != hashes[i] || file.mayReadContent {
			return false
		}
	}
	return true
}

// Check the import graph before inlining removes the reads. Only a single
// named getCollection import in the page is eligible. In particular a
// re-export or second import via a path alias is not a proven projection.
func (b *Builder) pageContentReads(entry *bundler.Module, bundle *bundler.Bundle, bnd *bundler.Bundler) *pageContentScope {
	// Only analyze fresh source entries. A cached MDX program may
	// already have lost its calls to an earlier inlining pass.
	if b.contentIndex.byName == nil || entry.SourceCode == "" {
		return nil
	}
	module := b.contentModulePath()
	imports := 0
	for _, m := range bundle.Modules {
		if m == nil || m.IsExternal || m.IsCSS || m.Path == module {
			continue
		}
		for _, spec := range m.Imports {
			resolved := bnd.Resolve(m.Path, spec)
			if resolved == entry.Path {
				return nil
			}
			if resolved != module {
				continue
			}
			if m != entry || b.contentMods[spec] != module {
				return nil
			}
			imports++
		}
	}
	prog := entry.Program
	if imports == 0 {
		if countIdentifier(prog.Body, "getCollection") != 0 || strings.Contains(entry.SourceCode, "getCollection") {
			return nil
		}
		return &pageContentScope{}
	}
	if imports != 1 {
		return nil
	}
	named := false
	for _, s := range prog.Body {
		imp, ok := s.(*ast.ImportStmt)
		if !ok || b.contentMods[strings.Trim(imp.Source, "\"'")] != module {
			continue
		}
		if named || imp.Default != "" || imp.Namespace != "" || len(imp.Named) != 1 || imp.Named[0].Local != "getCollection" || imp.Named[0].Remote != "getCollection" {
			return nil
		}
		named = true
	}
	if !named {
		return nil
	}
	return staticCollectionReads(prog)
}

// Match only strict, literal lookups after route parameter substitution and
// the same direct slug projection supported by the inliner. Count every
// reference independently, including those the expression walker skips.
func staticCollectionReads(prog *ast.Program) *pageContentScope {
	scope := &pageContentScope{}
	matched := 0
	accept := func(name string) bool {
		if name == "" || scope.Collection != "" && scope.Collection != name {
			return false
		}
		scope.Collection = name
		matched++
		return true
	}
	walkProgramExprs(prog, func(expr ast.Expr) bool {
		call, ok := expr.(*ast.CallExpr)
		if !ok {
			return true
		}
		if name, param, val := directCollectionCallback(call, "map"); name != "" && slugProjection(val, param) && accept(name) {
			if !onlyEnumeratesRoutes(prog, call) {
				scope.Membership = true
			}
		}
		if name, slug := literalSlugFind(call); name != "" && slug != "" {
			if scope.Collection != "" && scope.Collection != name {
				if scope.Related == nil {
					scope.Related = make(map[string]string)
				}
				if old := scope.Related[name]; old == "" || old == slug {
					scope.Related[name] = slug
					matched++
				}
			} else if (scope.Slug == "" || scope.Slug == slug) && accept(name) {
				scope.Slug = slug
			}
		}
		return true
	})
	reads := countIdentifier(prog.Body, "getCollection")
	if matched == 0 && reads == 1 && countIdentifier(prog.Body, "eval") == 0 {
		var direct string
		walkProgramExprs(prog, func(e ast.Expr) bool {
			c, ok := e.(*ast.CallExpr)
			if !ok || c.Optional {
				return true
			}
			m, ok := c.Callee.(*ast.MemberExpr)
			if !ok || m.Computed || m.Optional {
				return true
			}
			if prop, ok := m.Property.(*ast.Identifier); ok && prop.Name == "map" && metadataCallback(c, 1) {
				direct = metadataChain(m.Object)
				return direct == ""
			}
			return true
		})
		if direct != "" {
			return &pageContentScope{Collection: direct, Metadata: true}
		}
		if name := metadataListing(prog); name != "" {
			return &pageContentScope{Collection: name, Metadata: true}
		}
	}
	if matched == 0 || matched != reads {
		return nil
	}
	return scope
}

// The template executes on every build and each expansion is keyed by all
// its concrete params. A pure slug projection used exclusively to enumerate
// routes cannot change the rendering of an existing expansion.
func onlyEnumeratesRoutes(prog *ast.Program, call *ast.CallExpr) bool {
	for _, stmt := range prog.Body {
		ex, ok := stmt.(*ast.ExportStmt)
		if !ok {
			continue
		}
		fn, ok := ex.Declaration.(*ast.FnDecl)
		if !ok || fn.Name != "generateStaticParams" || len(fn.Body) != 1 {
			continue
		}
		ret, ok := fn.Body[0].(*ast.ReturnStmt)
		return ok && ret.Value == call && countIdentifier(prog.Body, fn.Name) == 0
	}
	return false
}

// Recognize a local collection list used only for length and metadata maps.
// This is deliberately stricter than looking for the words "html" or "body":
// sending a whole entry to a helper also makes the body observable.
func metadataListing(prog *ast.Program) string {
	for _, stmt := range prog.Body {
		if ex, ok := stmt.(*ast.ExportStmt); ok {
			stmt = ex.Declaration
		}
		fn, ok := stmt.(*ast.FnDecl)
		if !ok {
			continue
		}
		for _, st := range fn.Body {
			v, ok := st.(*ast.VarStmt)
			if !ok || v.Kind != ast.VarConst {
				continue
			}
			for _, d := range v.Decls {
				if d.Name == "" || d.IsDestructuring || d.Target != nil {
					continue
				}
				if name := metadataChain(d.Init); name != "" && metadataListUses(prog, d.Name) {
					return name
				}
			}
		}
	}
	return ""
}

func metadataChain(expr ast.Expr) string {
	call, ok := expr.(*ast.CallExpr)
	if !ok || call.Optional {
		return ""
	}
	if name := getCollectionName(call); name != "" {
		return name
	}
	mem, ok := call.Callee.(*ast.MemberExpr)
	if !ok || mem.Computed || mem.Optional {
		return ""
	}
	id, ok := mem.Property.(*ast.Identifier)
	if !ok {
		return ""
	}
	switch id.Name {
	case "sort", "filter":
		n := 1
		if id.Name == "sort" {
			n = 2
		}
		if !metadataCallback(call, n) {
			return ""
		}
	case "slice":
		for _, a := range call.Args {
			if lit, ok := a.(*ast.Literal); !ok || lit.Kind != ast.NumberLit {
				return ""
			}
		}
	default:
		return ""
	}
	return metadataChain(mem.Object)
}

func memberOf(expr ast.Expr, name string) string {
	m, ok := expr.(*ast.MemberExpr)
	if !ok || m.Computed || m.Optional {
		return ""
	}
	id, ok := m.Object.(*ast.Identifier)
	prop, named := m.Property.(*ast.Identifier)
	if !ok || id.Name != name || !named {
		return ""
	}
	return prop.Name
}

func metadataListUses(prog *ast.Program, name string) bool {
	matched := 0
	walkProgramExprs(prog, func(e ast.Expr) bool {
		if memberOf(e, name) == "length" {
			matched++
		}
		if c, ok := e.(*ast.CallExpr); ok && !c.Optional && memberOf(c.Callee, name) == "map" && metadataCallback(c, 1) {
			matched++
		}
		return true
	})
	return matched > 0 && matched == countIdentifier(prog.Body, name)
}

func metadataCallback(call *ast.CallExpr, n int) bool {
	if len(call.Args) != 1 {
		return false
	}
	cb, ok := call.Args[0].(*ast.ArrowFn)
	if !ok || cb.Function || cb.Async || cb.Generator || len(cb.Params) != n || len(cb.Body) != 1 || countIdentifier(cb.Body, "arguments") > 0 {
		return false
	}
	if _, ok := cb.Body[0].(*ast.ReturnStmt); !ok {
		return false
	}
	for _, p := range cb.Params {
		if p == nil || p.Name == "" || p.Target != nil || p.Pattern != "" || p.Default != nil || p.IsRest {
			return false
		}
		matched := 0
		walkProgramExprs(&ast.Program{Body: cb.Body}, func(e ast.Expr) bool {
			switch memberOf(e, p.Name) {
			case "slug", "path", "data":
				matched++
			}
			return true
		})
		if matched != countIdentifier(cb.Body, p.Name) {
			return false
		}
	}
	return true
}

// A page whose only dependency was the generated getCollection helper can
// discard that module's bindings once inlining has removed every reference.
// Keep the dependency graph and cache inputs intact. Other imports or live
// reads still need the complete module.
func (b *Builder) pageBindingSources(prog *ast.Program, sources []annotator.ModuleSource) []annotator.ModuleSource {
	if len(sources) != 1 || sources[0].Path != b.contentModulePath() || len(b.contentMods) == 0 {
		return sources
	}
	imported := false
	for _, stmt := range prog.Body {
		imp, ok := stmt.(*ast.ImportStmt)
		if !ok {
			continue
		}
		spec := strings.Trim(imp.Source, "\"'")
		if b.contentMods[spec] != sources[0].Path || imp.Default != "" || imp.Namespace != "" || len(imp.Named) != 1 || imp.Named[0].Remote != "getCollection" || imp.Named[0].Local != "getCollection" {
			return sources
		}
		imported = true
	}
	if imported && countIdentifier(prog.Body, "getCollection") == 0 && countIdentifier(prog.Body, "eval") == 0 {
		return nil
	}
	return sources
}
