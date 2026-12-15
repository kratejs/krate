package build

import (
	"crypto/sha256"
	"encoding/hex"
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

	"github.com/kratejs/krate/packages/compiler/ast"
	"github.com/kratejs/krate/packages/compiler/internal/bundler"
	"github.com/kratejs/krate/packages/compiler/internal/diag"
	"github.com/kratejs/krate/packages/compiler/internal/irtree"
	"github.com/kratejs/krate/packages/compiler/internal/resolver"
)

// vendorImport is a binding imported from an npm package that client code may
// call (date-fns format, nanoid, a zod schema). The hydration scripts are
// classic scripts, so these bindings are bundled by esbuild into an IIFE
// preamble inside the page script.
type vendorImport struct {
	Source   string // bare specifier
	Kind     string // "default", "namespace" or "named"
	Imported string // exported name for Kind "named"
	Local    string // binding name in the importing module
	Builtin  bool   // a Node built-in (node:fs, or a bare fs no package shadows)
	Dir      string // directory of the importing module (resolution base)
	File     string // importing module, for diagnostics
	Pos      ast.Pos
	// Chain is the import chain from the bundle's entry to File, for
	// diagnostics ("" when File is the entry).
	Chain    func() string
	Resolved string // resolved file ("" for built-ins)
}

// importChainOf returns a function that names the modules from the bundle's
// entry to a module (`src/pages/_layout.tsx > lib/queries.ts`), computed on
// first use.
func importChainOf(bundle *bundler.Bundle, root string) func(path string) string {
	var parent map[string]string
	var once sync.Once
	return func(path string) string {
		once.Do(func() {
			parent = map[string]string{}
			byPath := map[string]*bundler.Module{}
			var queue []string
			for _, m := range bundle.Modules {
				if m == nil {
					continue
				}
				byPath[m.Path] = m
				if m.IsEntry {
					parent[m.Path] = ""
					queue = append(queue, m.Path)
				}
			}
			for len(queue) > 0 {
				cur := queue[0]
				queue = queue[1:]
				m := byPath[cur]
				if m == nil || bundle.Resolver == nil {
					continue
				}
				for _, spec := range m.Imports {
					next := bundle.Resolver.Resolve(cur, spec)
					if _, seen := parent[next]; next == "" || seen || byPath[next] == nil {
						continue
					}
					parent[next] = cur
					queue = append(queue, next)
				}
			}
		})
		var names []string
		for p, ok := path, true; ok && p != ""; p, ok = parent[p] {
			rel := p
			if r, err := filepath.Rel(root, rel); err == nil && !strings.HasPrefix(r, "..") {
				rel = filepath.ToSlash(r)
			}
			names = append([]string{rel}, names...)
			if len(names) > 32 {
				break
			}
		}
		if len(names) < 2 {
			return ""
		}
		return strings.Join(names, " > ")
	}
}

// layoutVendorImports remembers each layout's npm bindings across builds, next
// to the layout emit cache whose hydration code references them.
var layoutVendorImports sync.Map // layout path -> []vendorImport

// collectVendorImports lists the npm bindings imported by the bundled modules.
// Compat runtime specifiers, Krate packages, Node built-ins and packages that
// are Krate source (workspace links) are not vendor code, except the files a
// package lists under `krate.vendor`.
func collectVendorImports(bundle *bundler.Bundle, root string) []vendorImport {
	var out []vendorImport
	chain := importChainOf(bundle, root)
	for _, m := range bundle.Modules {
		if m == nil || m.Program == nil || m.IsExternal || resolver.IsCompiledDependency(m.Path) {
			continue
		}
		for _, stmt := range m.Program.Body {
			imp, ok := stmt.(*ast.ImportStmt)
			if !ok {
				continue
			}
			src := strings.Trim(imp.Source, "\"'")
			// A Krate package's krate.vendor files are vendored too; the
			// resolved-path check below keeps its Krate source out.
			kratePkg := strings.HasPrefix(src, "@krate/") && src != "@krate/runtime" && !strings.HasPrefix(src, "@krate/runtime/")
			if !(isBarePackageImport(src) || kratePkg) || isCompatAliased(src) || isDataImportSpec(src) ||
				src == "server-only" || src == "client-only" {
				continue
			}
			builtin := strings.HasPrefix(src, "node:")
			resolved := ""
			if !builtin {
				resolved = bundle.Resolver.Resolve(m.Path, src)
				if resolved == "" && resolver.IsNodeBuiltin(src) {
					builtin = true
				} else if resolved == "" || isStylePath(resolved) {
					continue
				} else if !resolver.IsCompiledDependency(resolved) && !strings.EqualFold(filepath.Ext(resolved), ".cjs") {
					// Linked packages resolve to their source directory. Explicit
					// CommonJS entries still need esbuild's import interop.
					continue
				}
			}
			path := m.Path
			base := vendorImport{Source: src, Dir: filepath.Dir(m.Path), File: m.Path, Pos: imp.Position, Builtin: builtin, Resolved: resolved, Chain: func() string { return chain(path) }}
			if imp.Default != "" {
				v := base
				v.Kind, v.Local = "default", imp.Default
				out = append(out, v)
			}
			if imp.Namespace != "" {
				v := base
				v.Kind, v.Local = "namespace", imp.Namespace
				out = append(out, v)
			}
			for _, n := range imp.Named {
				local := n.Local
				if local == "" {
					local = n.Remote
				}
				v := base
				// The package is bundled by esbuild under its own export
				// names; a page-namespace rename never applies to them.
				v.Kind, v.Imported, v.Local = "named", bundler.OriginalName(n.Remote), local
				out = append(out, v)
			}
		}
	}
	return out
}

func isDataImportSpec(src string) bool {
	return strings.Contains(src, "?") || strings.HasSuffix(strings.ToLower(src), ".json")
}

func isStylePath(p string) bool {
	switch strings.ToLower(filepath.Ext(p)) {
	case ".css", ".scss", ".sass", ".less":
		return true
	}
	return false
}

// withVendorImportsFor prepends a bundled preamble to the hydration script for
// every npm binding the script references. Bindings used as island components
// are excluded (islands bundle their own copy). With shared set, a binding of
// a shared vendor package is read from its chunk instead (vendorchunks.go);
// the entries the script reads are returned. When the page's lazy chunks read
// some of its bindings, the bindings named by lazy are part of the preamble
// whether or not the script reads them, and the script publishes them for the
// chunks (see lazyVendorShare).
func (b *Builder) withVendorImportsFor(js string, candidates []vendorImport, islands []irtree.ExternalComponent, shared bool, lazy *lazyVendorShare) (string, []vendorEntryRef, error) {
	if len(candidates) == 0 {
		return js, nil, nil
	}
	used, err := usedVendorImports(candidates, islands, func(local string) bool { return lazy.has(local) }, js)
	if err != nil {
		return "", nil, err
	}
	if len(used) == 0 {
		return js, nil, nil
	}
	var names []string
	var entries []vendorEntryRef
	if shared {
		entryAt := map[[2]string]int{}
		inline := used[:0:0]
		for _, u := range used {
			pkg, id := b.sharedVendorFor(u.Resolved)
			if pkg == nil {
				inline = append(inline, u)
				continue
			}
			k := [2]string{resolver.PackageDirOf(u.Resolved), id}
			at, ok := entryAt[k]
			if !ok {
				at = len(entries)
				entryAt[k] = at
				entries = append(entries, vendorEntryRef{PkgDir: k[0], ID: id})
			}
			name := "*"
			switch u.Kind {
			case "default":
				name = "default"
			case "named":
				name = u.Imported
			}
			if !slices.Contains(entries[at].Names, name) {
				entries[at].Names = append(entries[at].Names, name)
			}
			v := vendorRegistry + "[" + strconv.Quote(id) + "]"
			switch u.Kind {
			case "default":
				v += `["default"]`
			case "named":
				v += "[" + strconv.Quote(u.Imported) + "]"
			}
			names = append(names, u.Local+"="+v)
		}
		used = inline
		for i := range entries {
			sort.Strings(entries[i].Names)
		}
	}
	pre := ""
	if len(used) > 0 {
		var err error
		if pre, err = b.vendorPreamble(used); err != nil {
			return "", nil, err
		}
		pre += "\n"
	}
	for _, u := range used {
		names = append(names, u.Local+"=__krateVendor["+strconv.Quote(u.Local)+"]")
	}
	return "(function(){\n" + pre + "var " + strings.Join(names, ",") + ";\n" + lazy.publishJS() + js + "\n})();", entries, nil
}

// usedVendorImports returns the candidates that one of the scripts in js
// references, or that force names, once per local name and sorted by it.
// Bindings used as island components are left out.
func usedVendorImports(candidates []vendorImport, islands []irtree.ExternalComponent, force func(local string) bool, js ...string) ([]vendorImport, error) {
	isIsland := map[string]bool{}
	for _, e := range islands {
		isIsland[e.Local] = true
		if i := strings.IndexByte(e.Local, '.'); i >= 0 {
			isIsland[e.Local[:i]] = true
		}
	}
	refs := make([]map[string]bool, len(js))
	for i, code := range js {
		refs[i] = irtree.JSIdentRefs(code)
	}
	seen := map[string]bool{}
	var used []vendorImport
	for _, c := range candidates {
		if seen[c.Local] || isIsland[c.Local] {
			continue
		}
		referenced := force != nil && force(c.Local)
		for _, r := range refs {
			referenced = referenced || r[c.Local]
		}
		if !referenced {
			continue
		}
		seen[c.Local] = true
		if c.Builtin {
			return nil, diag.Diagnostic{
				File: c.File, Line: c.Pos.Line, Col: c.Pos.Col,
				Message: "`" + c.Local + "` from \"" + c.Source + "\" is used by client code, but Node built-ins do not exist in the browser",
				Hint:    "move the call to a server action or generateStaticParams, or use a browser-safe package",
			}
		}
		used = append(used, c)
	}
	sort.Slice(used, func(i, j int) bool { return used[i].Local < used[j].Local })
	return used, nil
}

var vendorMemo sync.Map // *vendorBundle by key

// vendorBundle is a bundled vendor preamble and the files that went into it.
type vendorBundle struct {
	js     string
	inputs map[string]bool
}

// vendorPreamble bundles the bindings into `var __krateVendor=(()=>{...})();`.
func (b *Builder) vendorPreamble(used []vendorImport) (string, error) {
	vb, err := b.vendorBundleOf(used)
	if err != nil {
		return "", err
	}
	return vb.js, nil
}

// vendorBundleOf is vendorPreamble with the bundle's input files, which tell
// whether two bundles hold a copy of the same module.
func (b *Builder) vendorBundleOf(used []vendorImport) (*vendorBundle, error) {
	var src strings.Builder
	var exports []string
	for i, u := range used {
		tag := strconv.Quote(fmt.Sprintf("krate-vendor:%d:%s", i, u.Source))
		v := "__v" + strconv.Itoa(i)
		switch u.Kind {
		case "default":
			fmt.Fprintf(&src, "import %s from %s;\n", v, tag)
		case "namespace":
			fmt.Fprintf(&src, "import * as %s from %s;\n", v, tag)
		default:
			fmt.Fprintf(&src, "import { %s as %s } from %s;\n", u.Imported, v, tag)
		}
		exports = append(exports, v+" as "+strconv.Quote(u.Local))
	}
	fmt.Fprintf(&src, "export { %s };\n", strings.Join(exports, ", "))

	minify := b.shouldMinifyJS()
	var keySrc strings.Builder
	fmt.Fprintf(&keySrc, "%v|%v|%s\n", minify, b.DevMode, src.String())
	for _, u := range used {
		fmt.Fprintf(&keySrc, "%s|%s\n", u.Dir, u.Source)
	}
	sum := sha256.Sum256([]byte(keySrc.String()))
	key := hex.EncodeToString(sum[:])
	if v, ok := vendorMemo.Load(key); ok {
		return v.(*vendorBundle), nil
	}

	mode := "production"
	if b.DevMode {
		mode = "development"
	}
	// A package built on React (a toast helper, a motion utility) imports
	// react at load time; it runs on Preact's compat layer like the islands.
	var alias map[string]string
	if findPreactDir(b.Root) != "" {
		alias = islandAlias(b.Root, true)
	}
	sharedDirs := map[string]string{}
	for _, u := range used {
		if name := vendorPackageName(u.Source); name != "" {
			if _, ok := sharedDirs[name]; !ok {
				sharedDirs[name] = u.Dir
			}
		}
	}
	res := esbuildBuild(api.BuildOptions{
		Alias:             alias,
		AbsWorkingDir:     b.Root,
		Stdin:             &api.StdinOptions{Contents: src.String(), ResolveDir: b.Root, Sourcefile: "krate-vendor.js", Loader: api.LoaderJS},
		Bundle:            true,
		Write:             false,
		Metafile:          true,
		Format:            api.FormatIIFE,
		GlobalName:        "__krateVendor",
		Platform:          api.PlatformBrowser,
		Target:            api.ES2020,
		Conditions:        []string{mode},
		MinifyWhitespace:  minify,
		MinifyIdentifiers: minify,
		MinifySyntax:      minify,
		Define:            vendorImportMetaDefines(b.vendorDefines(mode)),
		Banner:            map[string]string{"js": vendorImportMetaBanner},
		LogLevel:          api.LogLevelSilent,
		Charset:           api.CharsetUTF8,
		Plugins: []api.Plugin{{
			Name: "krate-vendor-resolve",
			Setup: func(pb api.PluginBuild) {
				// A package the page imports is one module instance in the
				// bundle: an import of it from vendored code (a krate.vendor
				// engine linked from a workspace) resolves where the page's
				// own import does, not from the importer's real location.
				pb.OnResolve(api.OnResolveOptions{Filter: `^[@\w]`}, func(args api.OnResolveArgs) (api.OnResolveResult, error) {
					if resolvedBy(args.PluginData, vendorDedupeMark) || strings.HasPrefix(args.Path, "krate-vendor:") {
						return api.OnResolveResult{}, nil
					}
					dir, ok := sharedDirs[vendorPackageName(args.Path)]
					if !ok {
						return api.OnResolveResult{}, nil
					}
					r := pb.Resolve(args.Path, api.ResolveOptions{ResolveDir: dir, Kind: args.Kind, Importer: args.Importer, PluginData: innerResolveBy(args.PluginData, vendorDedupeMark)})
					if len(r.Errors) > 0 {
						return api.OnResolveResult{}, nil
					}
					return api.OnResolveResult{Path: r.Path, Namespace: r.Namespace, External: r.External, SideEffects: sideEffects(r.SideEffects)}, nil
				})
				pb.OnResolve(api.OnResolveOptions{Filter: `^krate-vendor:`}, func(args api.OnResolveArgs) (api.OnResolveResult, error) {
					rest := strings.TrimPrefix(args.Path, "krate-vendor:")
					colon := strings.IndexByte(rest, ':')
					idx, _ := strconv.Atoi(rest[:colon])
					spec := rest[colon+1:]
					r := pb.Resolve(spec, api.ResolveOptions{ResolveDir: used[idx].Dir, Kind: api.ResolveJSImportStatement})
					if len(r.Errors) > 0 {
						return api.OnResolveResult{}, fmt.Errorf("%s", r.Errors[0].Text)
					}
					return api.OnResolveResult{Path: r.Path, Namespace: r.Namespace, External: r.External}, nil
				})
			},
		}},
	})
	if len(res.Errors) > 0 {
		u, pkg, msg := vendorErrorSubject(used, res.Errors[0])
		if u.Chain != nil {
			if c := u.Chain(); c != "" {
				msg += " (imported through " + c + " > " + u.Source + ")"
			}
		}
		return nil, diag.Diagnostic{
			File: u.File, Line: u.Pos.Line, Col: u.Pos.Col,
			Message: "cannot bundle \"" + pkg + "\" for the browser: " + msg,
			Hint:    "the package is used by client code; make sure it ships a browser-compatible build, or call it in a server action instead",
		}
	}
	if len(res.OutputFiles) == 0 {
		return nil, fmt.Errorf("vendor bundle produced no output")
	}
	out := &vendorBundle{js: strings.TrimSpace(string(res.OutputFiles[0].Contents)), inputs: vendorBundleInputs(res.Metafile)}
	vendorMemo.Store(key, out)
	return out, nil
}

// vendorBundleInputs returns the files of a vendor bundle from its metafile,
// without the generated entry and esbuild's own inputs (`<define:...>`).
func vendorBundleInputs(metafile string) map[string]bool {
	var meta struct {
		Inputs map[string]json.RawMessage `json:"inputs"`
	}
	out := map[string]bool{}
	if json.Unmarshal([]byte(metafile), &meta) != nil {
		return out
	}
	for name := range meta.Inputs {
		// The entry is named relative to the working directory: under a root
		// reached through a symlink (macOS temp dirs) it carries a path prefix.
		if path.Base(filepath.ToSlash(name)) != "krate-vendor.js" && !strings.HasPrefix(name, "<") {
			out[name] = true
		}
	}
	return out
}

// vendorErrorSubject picks what a vendor bundle error is about: the page
// import to attribute it to, the package to name and the message text. When
// the failing import sits inside a package (a dependency of a dependency is
// missing), it names that package and the file holding the import, and
// attributes the error to the page import of that package when there is one.
// Location paths are relative to the project root (AbsWorkingDir).
func vendorErrorSubject(used []vendorImport, e api.Message) (vendorImport, string, string) {
	u := used[0]
	msg := e.Text
	for _, c := range used {
		if strings.Contains(msg, strconv.Quote(c.Source)) {
			return c, c.Source, msg
		}
	}
	if e.Location == nil || e.Location.File == "" || e.Location.File == "krate-vendor.js" {
		for _, c := range used {
			if strings.Contains(msg, c.Source) {
				return c, c.Source, msg
			}
		}
		return u, u.Source, msg
	}
	pkg := u.Source
	file := strings.ReplaceAll(e.Location.File, `\`, "/")
	if i := strings.LastIndex(file, "node_modules/"); i >= 0 {
		file = file[i:]
		if name := vendorPackageName(strings.TrimPrefix(file, "node_modules/")); name != "" {
			pkg = name
			for _, c := range used {
				if vendorPackageName(c.Source) == name {
					u = c
					break
				}
			}
		}
	}
	return u, pkg, msg + " (imported by " + file + ")"
}

// vendorDedupeMark names the vendor plugin in the mark of the nested resolve
// of a shared package (see innerResolve).
const vendorDedupeMark = "krate-vendor-dedupe"

// vendorPackageName returns the package of a bare specifier
// ("@scope/pkg/sub" -> "@scope/pkg"), or "" for a relative or node: path.
func vendorPackageName(spec string) string {
	if spec == "" || strings.HasPrefix(spec, ".") || strings.HasPrefix(spec, "/") || strings.Contains(spec, ":") {
		return ""
	}
	parts := strings.SplitN(spec, "/", 3)
	if strings.HasPrefix(spec, "@") {
		if len(parts) < 2 {
			return ""
		}
		return parts[0] + "/" + parts[1]
	}
	return parts[0]
}

func sideEffects(se bool) api.SideEffects {
	if se {
		return api.SideEffectsTrue
	}
	return api.SideEffectsFalse
}

// vendorImportMetaBanner defines the value vendored code reads as
// import.meta.url. The vendor bundle is a classic script, where esbuild turns
// `import.meta` into an empty object, so `new URL("./x.wasm", import.meta.url)`
// at module scope (three's DRACOLoader, for one) would throw while the page
// loads. It is the URL of the running script, or the page URL.
const vendorImportMetaBanner = `var __krateImportMetaURL=typeof document<"u"&&document.currentScript&&document.currentScript.src||(typeof location<"u"?location.href:"file:///");`

// vendorImportMetaDefines maps import.meta.url to the banner's variable.
func vendorImportMetaDefines(defs map[string]string) map[string]string {
	out := make(map[string]string, len(defs)+1)
	for k, v := range defs {
		out[k] = v
	}
	out["import.meta.url"] = "__krateImportMetaURL"
	return out
}
