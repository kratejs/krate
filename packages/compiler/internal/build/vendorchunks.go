package build

import (
	"encoding/json"
	"fmt"
	"path"
	"path/filepath"
	"slices"
	"sort"
	"strconv"
	"strings"
	"sync"

	"github.com/evanw/esbuild/pkg/api"

	"github.com/kratejs/krate/packages/compiler/internal/resolver"
)

// Shared vendor chunks.
//
// The krate.vendor code of a Krate package (the @krate/motion engine) is
// bundled once per site instead of into every page script that calls it.
// Every export of the package that points into its vendor files and that a
// page reads is an entry point of one esbuild build with code splitting,
// narrowed to the exports the site's pages read. The ES module chunks are
// turned into classic scripts that register their exports in
// globalThis.__krateV. The entry with the most code (the engine) and every
// chunk it reads form one file; the other chunks are grouped by the entries
// that read them, so only a page with a draggable element also loads the
// drag file. The files are written to chunks/c/ (which the router keeps
// loaded across navigations) and loaded after the runtime, before the page
// script, which reads its bindings from the registry. Dev builds and
// request-time pages keep the per-page preamble.
//
// A package is shared only when its vendor code is self-contained: an import
// of another package (three, konva) must resolve to the same module instance
// as the app's own import of it, which the per-page preamble guarantees.

// vendorRegistry is the global the shared vendor chunks register in.
const vendorRegistry = "__krateV"

// vendorEntryNS prefixes the virtual entry points of a narrowed build.
const vendorEntryNS = "krate-vendor-entry:"

// vendorEntryRef names one shared vendor entry a page reads bindings from.
type vendorEntryRef struct {
	PkgDir string
	ID     string   // registry key of the entry, e.g. "@krate/motion/engine"
	Names  []string // the exports the page reads, sorted; "*" for all
}

// sharedVendorPkg is the shared chunk build of one package.
type sharedVendorPkg struct {
	entries map[string]string // entry file -> registry id
	files   []*vendorFile     // in load order
	need    map[string][]int  // registry id of an entry -> indexes in files
}

// vendorChunk is one esbuild chunk of a shared vendor package as a classic
// script.
type vendorChunk struct {
	id   string
	js   string
	deps []string // registry ids of the chunks it reads
}

// vendorFile is one written chunk file: one or more vendorChunks.
type vendorFile struct {
	file string // path relative to outDir, under chunks/c/
	js   string
}

// vendorChunksOn reports whether a page's vendor code may come from shared
// chunks: static production pages, as for shared component chunks.
func (b *Builder) vendorChunksOn(mode RenderMode) bool {
	return !b.DevMode && mode == RenderSSG && b.Cfg.SharedChunksOn()
}

var sharedVendorMemo sync.Map // key -> *sharedVendorPkg (nil when not shareable)

// sharedVendorFor returns the shared build of the package that holds the
// resolved vendor file, or nil when the file is not a shareable entry.
func (b *Builder) sharedVendorFor(resolved string) (*sharedVendorPkg, string) {
	if resolved == "" {
		return nil, ""
	}
	pkgDir := resolver.PackageDirOf(resolved)
	if pkgDir == "" {
		return nil, ""
	}
	pkg := b.sharedVendorPackage(pkgDir, nil)
	if pkg == nil {
		return nil, ""
	}
	id, ok := pkg.entries[filepath.Clean(resolved)]
	if !ok {
		return nil, ""
	}
	return pkg, id
}

// sharedVendorPackage returns the shared build of a package. With used nil
// every entry keeps all its exports (the page builds read this one for the
// code a page may run); otherwise used lists, per entry, the exports the
// site's pages read, and the build keeps only those and what they need.
func (b *Builder) sharedVendorPackage(pkgDir string, used map[string][]string) *sharedVendorPkg {
	minify := b.shouldMinifyJS()
	defs := b.vendorDefines("production")
	defKeys := make([]string, 0, len(defs))
	for k, v := range defs {
		defKeys = append(defKeys, k+"="+v)
	}
	sort.Strings(defKeys)
	usedKeys := []string{"all"}
	if used != nil {
		usedKeys = usedKeys[:0]
		for id, names := range used {
			usedKeys = append(usedKeys, id+"="+strings.Join(names, ","))
		}
		sort.Strings(usedKeys)
	}
	key := fmt.Sprintf("%s|%v|%s|%s", pkgDir, minify, strings.Join(defKeys, "\x00"), strings.Join(usedKeys, "\x00"))
	if v, ok := sharedVendorMemo.Load(key); ok {
		return v.(*sharedVendorPkg)
	}
	pkg := b.buildSharedVendor(pkgDir, minify, defs, used)
	v, _ := sharedVendorMemo.LoadOrStore(key, pkg)
	return v.(*sharedVendorPkg)
}

// vendorEntryPoints lists the exports of a package that point into its
// krate.vendor files, as registry id -> package-relative file.
func vendorEntryPoints(pj resolver.PkgJSON) map[string]string {
	if pj.Name == "" || len(pj.Exports) == 0 || pj.Exports[0] != '{' {
		return nil
	}
	var exports map[string]json.RawMessage
	if json.Unmarshal(pj.Exports, &exports) != nil {
		return nil
	}
	out := map[string]string{}
	for sub, raw := range exports {
		if !strings.HasPrefix(sub, ".") || strings.Contains(sub, "*") {
			continue
		}
		var target string
		if json.Unmarshal(raw, &target) != nil {
			continue
		}
		rel := strings.TrimPrefix(target, "./")
		if rel == "" || strings.Contains(rel, "..") || !resolver.IsVendorPath(pj.Krate, rel) {
			continue
		}
		switch strings.ToLower(path.Ext(rel)) {
		case ".js", ".mjs", ".ts", ".mts", ".tsx", ".jsx":
		default:
			continue
		}
		id := pj.Name
		if sub != "." {
			id += "/" + strings.TrimPrefix(sub, "./")
		}
		out[id] = rel
	}
	return out
}

func (b *Builder) buildSharedVendor(pkgDir string, minify bool, defs map[string]string, used map[string][]string) *sharedVendorPkg {
	pj := resolver.ReadPkgJSON(pkgDir)
	if !strings.HasPrefix(pj.Name, "@krate/") {
		return nil
	}
	points := vendorEntryPoints(pj)
	if len(points) == 0 {
		return nil
	}
	ids := make([]string, 0, len(points))
	for id := range points {
		if used == nil || used[id] != nil {
			ids = append(ids, id)
		}
	}
	if len(ids) == 0 {
		return nil
	}
	sort.Strings(ids)

	pkg := &sharedVendorPkg{entries: map[string]string{}}
	entryPoints := make([]api.EntryPoint, len(ids))
	entryOut := map[string]string{} // output base name -> registry id
	virtual := map[string]string{}  // virtual entry -> its re-exports
	for i, id := range ids {
		file := filepath.Join(pkgDir, filepath.FromSlash(points[id]))
		pkg.entries[filepath.Clean(file)] = id
		name := "e" + strconv.Itoa(i)
		input := file
		if names := used[id]; names != nil && !slices.Contains(names, "*") {
			// An entry that re-exports only the used names, so the rest of
			// the module is tree-shaken.
			input = vendorEntryNS + strconv.Itoa(i)
			virtual[input] = "export { " + strings.Join(names, ", ") + " } from " + strconv.Quote(filepath.ToSlash(file)) + ";\n"
		}
		entryPoints[i] = api.EntryPoint{InputPath: input, OutputPath: name}
		entryOut[name+".js"] = id
	}

	selfContained := true
	var mu sync.Mutex
	outDir := filepath.Join(b.Root, ".krate-vendor-chunks")
	res := esbuildBuild(api.BuildOptions{
		EntryPointsAdvanced: entryPoints,
		AbsWorkingDir:       b.Root,
		Outdir:              outDir,
		ChunkNames:          "chunk-[hash]",
		Bundle:              true,
		Splitting:           true,
		Write:               false,
		Metafile:            true,
		Format:              api.FormatESModule,
		Platform:            api.PlatformBrowser,
		Target:              api.ES2020,
		Conditions:          []string{"production"},
		MinifyWhitespace:    minify,
		MinifyIdentifiers:   minify,
		MinifySyntax:        minify,
		Define:              defs,
		LogLevel:            api.LogLevelSilent,
		Charset:             api.CharsetUTF8,
		Plugins: []api.Plugin{{
			Name: "krate-vendor-shared",
			Setup: func(pb api.PluginBuild) {
				pb.OnResolve(api.OnResolveOptions{Filter: "^" + vendorEntryNS}, func(args api.OnResolveArgs) (api.OnResolveResult, error) {
					return api.OnResolveResult{Path: args.Path, Namespace: "krate-vendor-entry"}, nil
				})
				pb.OnLoad(api.OnLoadOptions{Filter: `.*`, Namespace: "krate-vendor-entry"}, func(args api.OnLoadArgs) (api.OnLoadResult, error) {
					src := virtual[args.Path]
					return api.OnLoadResult{Contents: &src, ResolveDir: pkgDir, Loader: api.LoaderJS}, nil
				})
				pb.OnResolve(api.OnResolveOptions{Filter: `^[@\w]`}, func(args api.OnResolveArgs) (api.OnResolveResult, error) {
					if filepath.IsAbs(args.Path) || vendorPackageName(args.Path) == pj.Name {
						return api.OnResolveResult{}, nil
					}
					mu.Lock()
					selfContained = false
					mu.Unlock()
					return api.OnResolveResult{Path: args.Path, External: true}, nil
				})
			},
		}},
	})
	if len(res.Errors) > 0 || !selfContained {
		return nil
	}

	var meta struct {
		Outputs map[string]struct {
			Imports []struct {
				Path string `json:"path"`
				Kind string `json:"kind"`
			} `json:"imports"`
		} `json:"outputs"`
	}
	if json.Unmarshal([]byte(res.Metafile), &meta) != nil {
		return nil
	}
	idOf := func(base string) string {
		if id, ok := entryOut[base]; ok {
			return id
		}
		return pj.Name + ":" + strings.TrimSuffix(base, ".js")
	}
	type out struct {
		base string
		js   string
		deps []string
	}
	outs := map[string]*out{}
	for _, f := range res.OutputFiles {
		base := filepath.Base(f.Path)
		if !strings.HasSuffix(base, ".js") {
			continue
		}
		outs[base] = &out{base: base, js: string(f.Contents)}
	}
	for key, o := range meta.Outputs {
		cur := outs[path.Base(key)]
		if cur == nil {
			continue
		}
		for _, imp := range o.Imports {
			if imp.Kind != "import-statement" {
				// A dynamic import would load an ES module chunk the
				// classic scripts cannot read.
				return nil
			}
			cur.deps = append(cur.deps, idOf(path.Base(imp.Path)))
		}
	}

	chunks := map[string]*vendorChunk{}
	for base, o := range outs {
		id := idOf(base)
		js, ok := b.classicVendorChunk(id, o.js, idOf, minify)
		if !ok {
			return nil
		}
		chunks[id] = &vendorChunk{id: id, js: js, deps: o.deps}
	}
	for _, id := range ids {
		if chunks[id] == nil {
			return nil
		}
	}

	// A load order with every chunk after the chunks it reads.
	var order []string
	seen := map[string]bool{}
	var visit func(id string)
	visit = func(id string) {
		if seen[id] {
			return
		}
		seen[id] = true
		deps := append([]string(nil), chunks[id].deps...)
		sort.Strings(deps)
		for _, d := range deps {
			visit(d)
		}
		order = append(order, id)
	}
	for _, id := range ids {
		visit(id)
	}
	closure := map[string]map[string]bool{}
	for _, id := range ids {
		set := map[string]bool{}
		var mark func(c string)
		mark = func(c string) {
			if set[c] {
				return
			}
			set[c] = true
			for _, d := range chunks[c].deps {
				mark(d)
			}
		}
		mark(id)
		closure[id] = set
	}

	// Files: the entry with the most code (the engine) and everything it
	// reads form one file; the rest of the chunks are grouped by the set of
	// other entries that read them, so a page loads the engine file plus one
	// small file per extra entry (drag, layout).
	baseID, baseSize := "", -1
	for _, id := range ids {
		n := 0
		for c := range closure[id] {
			n += len(chunks[c].js)
		}
		if n > baseSize {
			baseID, baseSize = id, n
		}
	}
	groupOf := map[string]string{}
	groupSize := map[string]int{}
	for _, c := range order {
		if closure[baseID][c] {
			groupOf[c] = ""
			continue
		}
		var readers []string
		for _, id := range ids {
			if id != baseID && closure[id][c] {
				readers = append(readers, id)
			}
		}
		groupOf[c] = strings.Join(readers, "\x00")
		groupSize[groupOf[c]] = len(readers)
	}
	var groups []string
	seenGroup := map[string]bool{}
	for _, c := range order {
		if g := groupOf[c]; !seenGroup[g] {
			seenGroup[g] = true
			groups = append(groups, g)
		}
	}
	// A chunk only reads chunks every entry that reaches it also reaches, so
	// a group reads only groups with more readers: those load first.
	sort.SliceStable(groups, func(i, j int) bool {
		gi, gj := groups[i], groups[j]
		if (gi == "") != (gj == "") {
			return gi == ""
		}
		if groupSize[gi] != groupSize[gj] {
			return groupSize[gi] > groupSize[gj]
		}
		return gi < gj
	})
	for _, g := range groups {
		var js strings.Builder
		for _, c := range order {
			if groupOf[c] == g {
				js.WriteString(chunks[c].js)
				js.WriteByte('\n')
			}
		}
		name := baseID
		if g != "" {
			name = strings.ReplaceAll(g, "\x00", "-")
		}
		code := strings.TrimSpace(js.String())
		file := sharedChunkDir + "/vendor-" + sharedChunkSlug(name) + "." + hashContent([]byte(code)) + ".js"
		pkg.files = append(pkg.files, &vendorFile{file: file, js: code})
	}
	pkg.need = map[string][]int{}
	for _, id := range ids {
		var need []int
		for i, g := range groups {
			for c := range closure[id] {
				if groupOf[c] == g {
					need = append(need, i)
					break
				}
			}
		}
		pkg.need[id] = need
	}
	return pkg
}

// classicVendorChunk turns an ES module chunk into a classic script that
// registers its exports under id and reads its imports from the registry.
// The imports are CommonJS-style modules over the registered objects, so a
// read is a live property access, as an ES module import is.
func (b *Builder) classicVendorChunk(id, esm string, idOf func(string) string, minify bool) (string, bool) {
	reg := "(globalThis." + vendorRegistry + "||(globalThis." + vendorRegistry + "={}))"
	res := esbuildBuild(api.BuildOptions{
		Stdin:             &api.StdinOptions{Contents: esm, ResolveDir: b.Root, Sourcefile: "krate-vendor-chunk.js", Loader: api.LoaderJS},
		Bundle:            true,
		Write:             false,
		Format:            api.FormatIIFE,
		GlobalName:        "__krateVc",
		Platform:          api.PlatformBrowser,
		Target:            api.ES2020,
		MinifyWhitespace:  minify,
		MinifyIdentifiers: minify,
		MinifySyntax:      minify,
		Define:            vendorImportMetaDefines(nil),
		Banner:            map[string]string{"js": "(function(){" + vendorImportMetaBanner},
		Footer:            map[string]string{"js": reg + "[" + strconv.Quote(id) + "]=__krateVc;})();"},
		LogLevel:          api.LogLevelSilent,
		Charset:           api.CharsetUTF8,
		Plugins: []api.Plugin{{
			Name: "krate-vendor-registry",
			Setup: func(pb api.PluginBuild) {
				pb.OnResolve(api.OnResolveOptions{Filter: `.*`}, func(args api.OnResolveArgs) (api.OnResolveResult, error) {
					if args.Kind == api.ResolveEntryPoint {
						return api.OnResolveResult{}, nil
					}
					return api.OnResolveResult{Path: idOf(path.Base(args.Path)), Namespace: "krate-vendor-registry"}, nil
				})
				pb.OnLoad(api.OnLoadOptions{Filter: `.*`, Namespace: "krate-vendor-registry"}, func(args api.OnLoadArgs) (api.OnLoadResult, error) {
					src := "module.exports=globalThis." + vendorRegistry + "[" + strconv.Quote(args.Path) + "];"
					return api.OnLoadResult{Contents: &src, Loader: api.LoaderJS}, nil
				})
			},
		}},
	})
	if len(res.Errors) > 0 || len(res.OutputFiles) == 0 {
		return "", false
	}
	return strings.TrimSpace(string(res.OutputFiles[0].Contents)), true
}

// vendorChunkFiles returns the chunk files the entries read, in load order,
// from the full builds (site nil) or the builds narrowed to the exports
// site lists per package directory and entry.
func vendorChunkFiles(b *Builder, refs []vendorEntryRef, site map[string]map[string][]string) []*vendorFile {
	var out []*vendorFile
	byPkg := map[string][]string{}
	var dirs []string
	for _, r := range refs {
		if _, ok := byPkg[r.PkgDir]; !ok {
			dirs = append(dirs, r.PkgDir)
		}
		byPkg[r.PkgDir] = append(byPkg[r.PkgDir], r.ID)
	}
	sort.Strings(dirs)
	for _, dir := range dirs {
		var used map[string][]string
		if site != nil {
			used = site[dir]
		}
		pkg := b.sharedVendorPackage(dir, used)
		if pkg == nil && used != nil {
			pkg = b.sharedVendorPackage(dir, nil)
		}
		if pkg == nil {
			continue
		}
		need := map[int]bool{}
		for _, id := range byPkg[dir] {
			for _, i := range pkg.need[id] {
				need[i] = true
			}
		}
		for i, f := range pkg.files {
			if need[i] {
				out = append(out, f)
			}
		}
	}
	return out
}

// vendorChunksJS joins the code of the chunks a page loads, for the passes
// that read the page's client code (runtime features, CSS class use).
func vendorChunksJS(b *Builder, refs []vendorEntryRef) string {
	var sb strings.Builder
	for _, c := range vendorChunkFiles(b, refs, nil) {
		sb.WriteString(c.js)
		sb.WriteString(";\n")
	}
	return sb.String()
}

// writeVendorChunks writes the shared vendor chunks the pages load and puts
// them first in each page's SharedJSFiles.
func (b *Builder) writeVendorChunks(results []*PageResult) error {
	// The exports the site reads, per package and entry.
	sets := map[string]map[string]map[string]bool{}
	for _, r := range results {
		if r == nil {
			continue
		}
		for _, e := range r.VendorEntries {
			if sets[e.PkgDir] == nil {
				sets[e.PkgDir] = map[string]map[string]bool{}
			}
			if sets[e.PkgDir][e.ID] == nil {
				sets[e.PkgDir][e.ID] = map[string]bool{}
			}
			for _, n := range e.Names {
				sets[e.PkgDir][e.ID][n] = true
			}
		}
	}
	site := map[string]map[string][]string{}
	for dir, entries := range sets {
		site[dir] = map[string][]string{}
		for id, names := range entries {
			list := make([]string, 0, len(names))
			for n := range names {
				list = append(list, n)
			}
			sort.Strings(list)
			site[dir][id] = list
		}
	}
	written := map[string]bool{}
	for _, r := range results {
		if r == nil || len(r.VendorEntries) == 0 {
			continue
		}
		chunks := vendorChunkFiles(b, r.VendorEntries, site)
		if len(chunks) == 0 {
			return fmt.Errorf("internal error: the shared vendor chunks of %s could not be built", r.OutName)
		}
		files := make([]string, 0, len(chunks))
		for _, c := range chunks {
			if !written[c.file] {
				written[c.file] = true
				if err := writeOutput(filepath.Join(b.Cfg.OutDir, filepath.FromSlash(c.file)), []byte(c.js)); err != nil {
					return err
				}
			}
			files = append(files, c.file)
		}
		r.SharedJSFiles = append(files, r.SharedJSFiles...)
	}
	return nil
}
