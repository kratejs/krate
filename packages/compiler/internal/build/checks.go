package build

import (
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"regexp"
	"strings"

	"github.com/kratejs/krate/packages/compiler/internal/astprint"
	"github.com/kratejs/krate/packages/compiler/internal/check"
	"github.com/kratejs/krate/packages/compiler/internal/css"
)

// checksConfig builds the check package config from the project's `checks` key.
// An absent key yields an inactive config so compiler-enforced gates are
// strictly opt-in; `krate check` uses check.DefaultConfig() instead when the
// key is absent (explicit invocation should run the built-ins).
func (b *Builder) checksConfig() (check.Config, error) {
	cfg, err := check.FromMap(b.Cfg.Checks, b.Root, b.scriptEnv())
	if err != nil {
		return check.Config{}, err
	}
	// Resolve custom rule module paths relative to the project root.
	for i, m := range cfg.Custom {
		if m != "" && !filepath.IsAbs(m) {
			cfg.Custom[i] = filepath.Join(b.Root, m)
		}
	}
	return cfg, nil
}

type preparedQualityChecks struct {
	cfg   check.Config
	pages []check.Page
}

// prepareQualityChecks snapshots the check config and page metrics while
// OutDir still holds the pre-rename chunk filenames, so the check pass itself
// can run concurrently with post-HTML build stages without racing on renames.
func (b *Builder) prepareQualityChecks(results []*PageResult, runtimeJSFile string) (*preparedQualityChecks, error) {
	cfg, err := b.checksConfig()
	if err != nil {
		return nil, fmt.Errorf("checks config: %w", err)
	}
	if !cfg.Active {
		return nil, nil
	}
	pages := b.checkPages(results, runtimeJSFile)
	cfg.Routes = routeSet(pages)
	return &preparedQualityChecks{cfg: cfg, pages: pages}, nil
}

// runPreparedQualityChecks evaluates prepared quality gates and returns any
// formatted report to print plus an error when findings meet fail-on.
func (b *Builder) runPreparedQualityChecks(prep *preparedQualityChecks) (string, error) {
	if prep == nil {
		return "", nil
	}
	cfg := prep.cfg
	pages := prep.pages
	b.attachPrograms(pages, cfg)
	findings, err := check.Run(cfg, pages)
	if err != nil {
		return "", fmt.Errorf("running checks: %w", err)
	}
	var out strings.Builder
	if len(findings) == 0 {
		if b.Verbose {
			fmt.Fprintf(&out, "  %s+%s Quality checks passed (%d pages)\n", cGreen, cReset, len(pages))
		}
		return out.String(), nil
	}

	// In-build reporting stays quiet: print only error findings (verbose also
	// shows warnings), then a one-line summary. `krate check` prints the full
	// report via check.Format.
	fopts := check.DefaultFormatOptions()
	errs, warns := check.Counts(findings)
	shown := findings
	if !b.Verbose {
		shown = nil
		for _, f := range findings {
			if f.Severity == check.Error {
				shown = append(shown, f)
			}
		}
	}
	if len(shown) > 0 {
		out.WriteString(check.FormatWith(shown, fopts))
	}
	fmt.Fprintf(&out, "  %s*%s Checks: %s\n", cCyan, cReset, check.Summary(errs, warns, fopts))

	if check.Failing(findings, cfg.FailOn) {
		return out.String(), fmt.Errorf("quality checks failed (%d error(s))", errs)
	}
	return out.String(), nil
}

// runQualityChecks evaluates the configured rules against the built pages,
// prints findings, and returns an error when any finding meets the fail-on
// threshold. Called at the end of BuildAll. A no-op when checks are absent.
func (b *Builder) runQualityChecks(results []*PageResult, runtimeJSFile string) error {
	prep, err := b.prepareQualityChecks(results, runtimeJSFile)
	if err != nil {
		return err
	}
	report, err := b.runPreparedQualityChecks(prep)
	if report != "" {
		fmt.Print(report)
	}
	return err
}

// checkPages converts page results into the check package's page surface,
// computing each route's client JS weight (page hydration + shared runtime).
func (b *Builder) checkPages(results []*PageResult, runtimeJSFile string) []check.Page {
	runtimeBytes := fileSize(filepath.Join(b.Cfg.OutDir, runtimeJSFile))
	pages := make([]check.Page, 0, len(results))
	for _, r := range results {
		if r == nil || r.IsErrorPage {
			continue
		}
		hydrationBytes := len(r.HydrationJS)
		jsBytes := hydrationBytes
		if pageNeedsRuntime(r) {
			jsBytes += runtimeBytes
		}
		pages = append(pages, check.Page{
			Route:          routeFromOutName(r.OutName),
			RelSource:      r.SourcePath,
			HTML:           r.FinalHTML,
			JSBytes:        jsBytes,
			HydrationBytes: hydrationBytes,
			IslandBytes:    islandBytesForJSText(b.Cfg.OutDir, r.HydrationJS),
			CSSBytes:       len(css.StripPartMarkers(r.CSS)),
			Program:        r.Program,
		})
	}
	return pages
}

// CheckSite runs the quality-gate rules against an already-built output
// directory by re-reading the emitted HTML. This backs the `krate check`
// command, which validates the shipped artifact exactly as a host would serve
// it. When `checks` is absent the built-in defaults are used.
func (b *Builder) CheckSite(useDefaults bool) ([]check.Finding, check.Config, error) {
	cfg, err := b.checksConfig()
	if err != nil {
		return nil, cfg, fmt.Errorf("checks config: %w", err)
	}
	if useDefaults && b.Cfg.Checks == nil {
		cfg = check.DefaultConfig()
		cfg.Root = b.Root
		cfg.Env = b.scriptEnv()
	}
	if !cfg.Active {
		return nil, cfg, nil
	}

	pages, err := b.loadBuiltPages()
	if err != nil {
		return nil, cfg, err
	}
	b.attachPrograms(pages, cfg)
	cfg.Routes = routeSet(pages)
	findings, err := check.Run(cfg, pages)
	if err != nil {
		return nil, cfg, err
	}
	return findings, cfg, nil
}

// attachPrograms gives AST-based rules a parsed program for every page. Pages
// replayed from the build cache, and every page under `krate check` (which only
// reads dist/), carry no in-memory AST; without this their AST rules and
// custom-rule `page.ast` would silently see null. Custom rules always get the
// freshly parsed source so cold, warm and `krate check` runs see the same shape.
func (b *Builder) attachPrograms(pages []check.Page, cfg check.Config) {
	for i := range pages {
		p := &pages[i]
		if p.RelSource == "" || (p.Program != nil && len(cfg.Custom) == 0) {
			continue
		}
		switch strings.ToLower(filepath.Ext(p.RelSource)) {
		case ".tsx", ".ts", ".jsx", ".js":
		default:
			continue
		}
		src := p.RelSource
		if !filepath.IsAbs(src) {
			src = filepath.Join(b.Root, filepath.FromSlash(src))
		}
		data, err := os.ReadFile(src)
		if err != nil {
			continue
		}
		prog, perrs, _ := astprint.Parse(string(data))
		if len(perrs) == 0 && prog != nil {
			p.Program = prog
		}
	}
}

// loadBuiltPages walks the output directory collecting each page's final HTML
// and JS weight from disk.
func (b *Builder) loadBuiltPages() ([]check.Page, error) {
	manifest, err := readManifestPages(b.Cfg.OutDir)
	if err != nil {
		return nil, err
	}
	runtimeBytes := fileSize(filepath.Join(b.Cfg.OutDir, manifest.runtimeJS()))
	if manifest.RouterJS != "" {
		// The runtime loads the router chunk on every page that loads it.
		runtimeBytes += fileSize(filepath.Join(b.Cfg.OutDir, "chunks", manifest.RouterJS))
	}

	var pages []check.Page
	err = filepath.WalkDir(b.Cfg.OutDir, func(path string, d os.DirEntry, err error) error {
		if err != nil {
			return nil
		}
		if d.IsDir() {
			// Skip asset dirs that never contain pages.
			switch d.Name() {
			case "chunks", "_krate", "node_modules", ".krate":
				return filepath.SkipDir
			}
			return nil
		}
		if d.Name() != "index.html" {
			return nil
		}
		rel, err := filepath.Rel(b.Cfg.OutDir, filepath.Dir(path))
		if err != nil {
			return nil
		}
		route := routeFromRel(rel)

		data, err := os.ReadFile(path)
		if err != nil {
			return nil
		}
		hydrationBytes := pageJSBytes(filepath.Dir(path))
		jsBytes := hydrationBytes
		html := string(data)
		// A page that does not link the runtime chunk does not load it.
		if rt := manifest.runtimeJS(); rt != "" && strings.Contains(html, rt) {
			jsBytes += runtimeBytes
		}
		pages = append(pages, check.Page{
			Route:          route,
			RelSource:      manifest.sourceFor(route),
			HTML:           html,
			JSBytes:        jsBytes,
			HydrationBytes: hydrationBytes,
			IslandBytes:    islandBytesForPage(b.Cfg.OutDir, filepath.Dir(path), html),
			CSSBytes:       pageCSSBytes(b.Cfg.OutDir, html),
		})
		return nil
	})
	if err != nil {
		return nil, err
	}
	return pages, nil
}

var islandChunkRe = regexp.MustCompile(`chunks/island_[A-Za-z0-9]+\.js`)
var islandSharedRe = regexp.MustCompile(`\./((?:isl|isr)-[A-Za-z0-9]+\.js)`)

// islandChunkBytes is the size of an island entry plus the shared chunks it
// imports (each file counted once through seen).
func islandChunkBytes(outDir, rel string, seen map[string]bool) int {
	if seen[rel] {
		return 0
	}
	seen[rel] = true
	path := filepath.Join(outDir, filepath.FromSlash(rel))
	total := fileSize(path)
	data, err := os.ReadFile(path)
	if err != nil {
		return total
	}
	for _, m := range islandSharedRe.FindAllStringSubmatch(string(data), -1) {
		total += islandChunkBytes(outDir, "chunks/"+m[1], seen)
	}
	return total
}

var cssLinkRe = regexp.MustCompile(`(?i)<link[^>]+href=["']([^"']+\.css)["']`)

// islandBytesForJSText sums the generated island chunks referenced by a page
// hydration script. Island URLs are already resolved to /chunks/... paths.
func islandBytesForJSText(outDir, js string) int {
	seen := map[string]bool{}
	total := 0
	for _, rel := range islandChunkRe.FindAllString(js, -1) {
		total += islandChunkBytes(outDir, rel, seen)
	}
	return total
}

// islandBytesForPage handles `krate check`, where the hydration script is on
// disk rather than in memory.
func islandBytesForPage(outDir, pageDir, html string) int {
	seen := map[string]bool{}
	total := 0
	add := func(src string) {
		for _, rel := range islandChunkRe.FindAllString(src, -1) {
			total += islandChunkBytes(outDir, rel, seen)
		}
	}
	add(html)
	entries, err := os.ReadDir(pageDir)
	if err != nil {
		return total
	}
	for _, e := range entries {
		if e.IsDir() || !strings.HasSuffix(e.Name(), ".js") || strings.HasSuffix(e.Name(), ".map") {
			continue
		}
		data, err := os.ReadFile(filepath.Join(pageDir, e.Name()))
		if err == nil {
			add(string(data))
		}
	}
	return total
}

// pageCSSBytes sums same-origin stylesheet links from the final document.
func pageCSSBytes(outDir, html string) int {
	seen := map[string]bool{}
	total := 0
	for _, m := range cssLinkRe.FindAllStringSubmatch(html, -1) {
		href := m[1]
		if strings.HasPrefix(href, "http://") || strings.HasPrefix(href, "https://") || strings.HasPrefix(href, "//") {
			continue
		}
		href = strings.TrimPrefix(href, "/")
		if seen[href] {
			continue
		}
		seen[href] = true
		total += fileSize(filepath.Join(outDir, filepath.FromSlash(href)))
	}
	return total
}

// routeFromRel converts a dist-relative directory to a URL route.
func routeFromRel(rel string) string {
	rel = filepath.ToSlash(rel)
	if rel == "." || rel == "" {
		return "/"
	}
	return "/" + strings.TrimPrefix(rel, "/")
}

// pageJSBytes sums the size of every .js file colocated with a page's
// index.html (the hashed hydration bundle).
func pageJSBytes(dir string) int {
	entries, err := os.ReadDir(dir)
	if err != nil {
		return 0
	}
	total := 0
	for _, e := range entries {
		if e.IsDir() {
			continue
		}
		name := e.Name()
		if !strings.HasSuffix(name, ".js") || strings.HasSuffix(name, ".map") {
			continue
		}
		total += fileSize(filepath.Join(dir, name))
	}
	return total
}

func fileSize(path string) int {
	if path == "" {
		return 0
	}
	info, err := os.Stat(path)
	if err != nil {
		return 0
	}
	return int(info.Size())
}

// manifestInfo is the subset of dist/manifest.json needed to map routes to
// source files and locate the shared runtime chunk. Page mode arrives as a
// number in manifest.json (RenderMode) but as a string in server-manifest.json,
// so it is decoded leniently.
type manifestInfo struct {
	Pages            []manifestPageInfo `json:"pages"`
	RuntimeJS        string             `json:"runtimeJS"`
	RouterJS         string             `json:"routerJS"`
	StaticOnlyRoutes []string           `json:"staticOnlyRoutes"`
}

type manifestPageInfo struct {
	Route  string          `json:"route"`
	Source string          `json:"source"`
	Mode   json.RawMessage `json:"mode"`
}

// modeString renders a page's stored render mode as its label.
func (p manifestPageInfo) modeString() string {
	if len(p.Mode) == 0 {
		return ""
	}
	var s string
	if err := json.Unmarshal(p.Mode, &s); err == nil {
		return s
	}
	var n int
	if err := json.Unmarshal(p.Mode, &n); err == nil {
		return RenderMode(n).String()
	}
	return ""
}

func (m manifestInfo) runtimeJS() string { return m.RuntimeJS }

func (m manifestInfo) sourceFor(route string) string {
	for _, p := range m.Pages {
		if p.Route == route {
			return p.Source
		}
	}
	return ""
}

// readManifestPages loads dist/manifest.json. A missing manifest is not an
// error (e.g. a plugin-only build); callers fall back to route-derived data.
func readManifestPages(outDir string) (manifestInfo, error) {
	var m manifestInfo
	data, err := os.ReadFile(ResolveManifestPath(outDir, "manifest.json"))
	if err != nil {
		return m, nil
	}
	if err := json.Unmarshal(data, &m); err != nil {
		return m, err
	}
	return m, nil
}

// routeSet builds the normalized route inventory (with and without trailing
// slashes) used by the broken-link rule.
func routeSet(pages []check.Page) map[string]bool {
	set := map[string]bool{}
	for _, p := range pages {
		r := p.Route
		if r == "" {
			r = "/"
		}
		trimmed := strings.TrimSuffix(r, "/")
		set[r] = true
		set[trimmed] = true
		set[trimmed+"/"] = true
	}
	return set
}
