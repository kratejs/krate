package build

import (
	"fmt"
	"os"
	"path/filepath"
	"regexp"
	"strings"
	"sync"

	"github.com/evanw/esbuild/pkg/api"
	"github.com/kratejs/krate/packages/compiler/internal/bundler"
	"github.com/kratejs/krate/packages/compiler/internal/sitepath"
)

// islandCSSSink collects the stylesheets a compiled package island imports.
type islandCSSSink struct {
	root  string
	base  string // site base path for asset URLs
	mu    sync.Mutex
	files []string
	seen  map[string]bool
	// assets maps the asset files the islands import to their hashed URLs.
	assets map[string]string
	// classes are the scoped classes of the CSS modules the islands import.
	classes map[string]bool
}

func (s *islandCSSSink) addClasses(mapping map[string]string) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.classes == nil {
		s.classes = map[string]bool{}
	}
	for _, scoped := range mapping {
		for _, cls := range strings.Fields(scoped) {
			s.classes[cls] = true
		}
	}
}

func (b *Builder) newIslandSink() *islandCSSSink {
	return &islandCSSSink{root: b.Root, base: b.Cfg.BaseURLPath()}
}

func (s *islandCSSSink) addAsset(path, url string) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.assets == nil {
		s.assets = map[string]string{}
	}
	s.assets[path] = url
}

func (s *islandCSSSink) add(path string) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.seen == nil {
		s.seen = map[string]bool{}
	}
	if !s.seen[path] {
		s.seen[path] = true
		s.files = append(s.files, path)
	}
}

func (s *islandCSSSink) mergeFrom(other *islandCSSSink) {
	if s == nil || other == nil || s == other {
		return
	}
	other.mu.Lock()
	files := append([]string(nil), other.files...)
	var assets map[string]string
	if len(other.assets) > 0 {
		assets = make(map[string]string, len(other.assets))
		for k, v := range other.assets {
			assets[k] = v
		}
	}
	var classes map[string]bool
	if len(other.classes) > 0 {
		classes = make(map[string]bool, len(other.classes))
		for k, v := range other.classes {
			classes[k] = v
		}
	}
	other.mu.Unlock()

	s.mu.Lock()
	defer s.mu.Unlock()
	if len(files) > 0 {
		if s.seen == nil {
			s.seen = map[string]bool{}
		}
		for _, f := range files {
			if !s.seen[f] {
				s.seen[f] = true
				s.files = append(s.files, f)
			}
		}
	}
	if len(assets) > 0 {
		if s.assets == nil {
			s.assets = map[string]string{}
		}
		for k, v := range assets {
			s.assets[k] = v
		}
	}
	if len(classes) > 0 {
		if s.classes == nil {
			s.classes = map[string]bool{}
		}
		for k, v := range classes {
			s.classes[k] = v
		}
	}
}

// islandStyles is the CSS pulled in by a page's compiled package islands.
type islandStyles struct {
	CSS    string
	Assets map[string]string // asset source path -> hashed site URL
	Deps   []string          // stylesheets and every file they read
	// Classes are the scoped classes of the CSS modules the islands import;
	// page CSS pruning keeps them all.
	Classes map[string]bool
}

// islandCSSPlugin turns stylesheet imports of an island bundle into empty
// modules (esbuild cannot write CSS from an in-memory build) and records the
// resolved files so they can be built through the normal CSS path. A CSS
// Module import yields its Krate class mapping.
func islandCSSPlugin(sink *islandCSSSink) api.Plugin {
	const name = "krate-island-css"
	return api.Plugin{
		Name: name,
		Setup: func(pb api.PluginBuild) {
			pb.OnResolve(api.OnResolveOptions{Filter: `\.css$`}, func(args api.OnResolveArgs) (api.OnResolveResult, error) {
				if resolvedBy(args.PluginData, name) {
					return api.OnResolveResult{}, nil
				}
				res := pb.Resolve(args.Path, api.ResolveOptions{
					Kind:       args.Kind,
					ResolveDir: args.ResolveDir,
					Importer:   args.Importer,
					PluginData: innerResolveBy(args.PluginData, name),
				})
				if len(res.Errors) > 0 {
					return api.OnResolveResult{}, fmt.Errorf("%s", res.Errors[0].Text)
				}
				if res.External {
					return api.OnResolveResult{Path: args.Path, External: true}, nil
				}
				sink.add(res.Path)
				return api.OnResolveResult{Path: res.Path, Namespace: "krate-island-css"}, nil
			})
			registerAssetImports(pb, sink.base, sink.addAsset)
			pb.OnLoad(api.OnLoadOptions{Filter: `.*`, Namespace: "krate-island-css"}, func(args api.OnLoadArgs) (api.OnLoadResult, error) {
				contents := "export default {};\n"
				if strings.HasSuffix(args.Path, ".module.css") {
					mapping, _, err := bundler.CSSModuleMapping(sink.root, args.Path)
					if err != nil {
						return api.OnLoadResult{}, err
					}
					sink.addClasses(mapping)
					contents = moduleMappingJS(mapping)
				}
				return api.OnLoadResult{Contents: &contents, Loader: api.LoaderJS}, nil
			})
		},
	}
}

// islandAssetFilter matches the asset imports page bundles turn into URLs
// (see bundler.IsAssetFile), with an optional ?url query.
var islandAssetFilter = `\.(?i:png|jpe?g|gif|webp|avif|svg|ico|bmp|wasm|glb|gltf|obj|mtl|bin|hdr|exr|mp4|webm|ogv|mp3|wav|ogg|flac|woff2?|ttf|otf|eot)(\?url)?$`

// svgDefaultImport finds an SVG default import rendered as a JSX element
// (`import Logo from "./logo.svg"` then `<Logo />`), the SVGR convention.
var svgDefaultImport = regexp.MustCompile(`import\s+([A-Za-z_$][\w$]*)\s+from\s+["']([^"']+\.svg)["']`)

// registerAssetImports makes an asset import in an esbuild-built client or
// server module the file's hashed URL under base, as it is in pages. record,
// when set, collects the file for the build to copy.
func registerAssetImports(pb api.PluginBuild, base string, record func(path, url string)) {
	const name = "krate-island-asset"
	pb.OnResolve(api.OnResolveOptions{Filter: islandAssetFilter}, func(args api.OnResolveArgs) (api.OnResolveResult, error) {
		if resolvedBy(args.PluginData, name) || (args.Namespace != "file" && args.Namespace != "") {
			return api.OnResolveResult{}, nil
		}
		spec := strings.TrimSuffix(args.Path, "?url")
		if !bundler.IsAssetFile(spec) {
			return api.OnResolveResult{}, nil
		}
		res := pb.Resolve(spec, api.ResolveOptions{Kind: args.Kind, ResolveDir: args.ResolveDir, Importer: args.Importer, PluginData: innerResolveBy(args.PluginData, name)})
		if len(res.Errors) > 0 || res.External {
			return api.OnResolveResult{}, nil
		}
		if strings.EqualFold(filepath.Ext(spec), ".svg") && !strings.HasSuffix(args.Path, "?url") {
			if err := svgComponentError(args.Importer, args.Path); err != nil {
				return api.OnResolveResult{}, err
			}
		}
		data, err := os.ReadFile(res.Path)
		if err != nil {
			return api.OnResolveResult{}, err
		}
		url := bundler.AssetURL(filepath.Base(res.Path), data)
		if record != nil {
			record(res.Path, url)
		}
		return api.OnResolveResult{Path: res.Path, Namespace: "krate-island-asset", PluginData: sitepath.Join(base, url)}, nil
	})
	pb.OnLoad(api.OnLoadOptions{Filter: `.*`, Namespace: "krate-island-asset"}, func(args api.OnLoadArgs) (api.OnLoadResult, error) {
		url, _ := args.PluginData.(string)
		contents := "export default " + jsString(url) + ";\n"
		return api.OnLoadResult{Contents: &contents, Loader: api.LoaderJS, WatchFiles: []string{args.Path}}, nil
	})
}

// svgComponentError reports an SVG import that importer renders as a
// component: Krate gives the file URL, so <Logo /> would not render.
func svgComponentError(importer, spec string) error {
	src, err := os.ReadFile(importer)
	if err != nil {
		return nil
	}
	for _, m := range svgDefaultImport.FindAllStringSubmatch(string(src), -1) {
		if m[2] != spec {
			continue
		}
		if regexp.MustCompile(`<` + regexp.QuoteMeta(m[1]) + `[\s/>]`).Match(src) {
			return fmt.Errorf("%s from %q is rendered as a component (<%s />), but an SVG import is the file URL in Krate (Next.js gets a component from SVGR). Render it with <img src={%s} alt=\"\" />, or paste the SVG markup into a component", m[1], spec, m[1], m[1])
		}
	}
	return nil
}

// buildIslandStyles builds the collected stylesheets with the page pipeline.
func (b *Builder) buildIslandStyles(sink *islandCSSSink) (*islandStyles, error) {
	if len(sink.files) == 0 && len(sink.assets) == 0 {
		return nil, nil
	}
	out := &islandStyles{Assets: map[string]string{}, Classes: sink.classes}
	for src, url := range sink.assets {
		out.Assets[src] = url
	}
	var sb strings.Builder
	for _, file := range sink.files {
		res, err := bundler.BuildStylesheet(b.Root, file)
		if err != nil {
			return nil, fmt.Errorf("island stylesheet %s: %w", file, err)
		}
		sb.WriteString("\n")
		sb.WriteString(res.CSS)
		for src, url := range res.Assets {
			out.Assets[src] = url
		}
		out.Deps = append(out.Deps, file)
		out.Deps = append(out.Deps, res.Deps...)
		for _, d := range res.Warnings {
			fmt.Fprintf(b.stderr(), "  %sWarning:%s %s\n", cYellow, cReset, d.Error())
		}
	}
	out.CSS = sb.String()
	return out, nil
}
