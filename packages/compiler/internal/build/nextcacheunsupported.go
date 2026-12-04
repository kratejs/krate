package build

import (
	"errors"
	"os"
	"path/filepath"
	"regexp"
	"strings"

	"github.com/kratejs/krate/packages/compiler/ast"
	"github.com/kratejs/krate/packages/compiler/internal/diag"
)

// nextCacheUnsupportedHints maps the next/cache exports Krate does not
// implement to the replacement to suggest.
var nextCacheUnsupportedHints = map[string]string{
	"cacheLife":          "set `export const revalidate` on the page or the `revalidate` option of fetch/unstable_cache",
	"unstable_cacheLife": "set `export const revalidate` on the page or the `revalidate` option of fetch/unstable_cache",
	"cacheTag":           "pass tags through fetch(url, { next: { tags } }) or unstable_cache(fn, keys, { tags })",
	"unstable_cacheTag":  "pass tags through fetch(url, { next: { tags } }) or unstable_cache(fn, keys, { tags })",
	"updateTag":          "call revalidateTag from a server action instead",
	"refresh":            "use the router refresh() from @krate/runtime",
}

var (
	nextCacheImportStmt = regexp.MustCompile(`(?m)^[ \t]*import[ \t]+(?:type[ \t]+)?\{([^}]*)\}[ \t]*from[ \t]+["']next/cache["']`)
	useCacheDirectiveRe = regexp.MustCompile(`(?m)^[ \t]*["']use cache(?::[a-z-]+)?["']`)
)

// nextCacheFinding is one unsupported next/cache import name in a source.
type nextCacheFinding struct {
	name      string
	line, col int
}

// findUnsupportedNextCache lists the unsupported names a source imports from
// next/cache, in source order.
func findUnsupportedNextCache(src string) []nextCacheFinding {
	var out []nextCacheFinding
	for _, loc := range nextCacheImportStmt.FindAllStringSubmatchIndex(src, -1) {
		off := loc[2]
		for _, spec := range strings.Split(src[loc[2]:loc[3]], ",") {
			start := off
			off += len(spec) + 1
			name := strings.TrimSpace(strings.TrimPrefix(strings.TrimSpace(spec), "type "))
			if a, _, ok := strings.Cut(name, " as "); ok {
				name = strings.TrimSpace(a)
			}
			if _, bad := nextCacheUnsupportedHints[name]; !bad {
				continue
			}
			at := start + strings.Index(spec, name)
			line := 1 + strings.Count(src[:at], "\n")
			out = append(out, nextCacheFinding{name, line, at - (strings.LastIndex(src[:at], "\n") + 1) + 1})
		}
	}
	return out
}

// checkNextCache reports the next/cache APIs Krate does not implement. An
// import of cacheLife, cacheTag and the like is an error naming the file and
// the import: left alone, esbuild bundles the real next package and fails
// inside it. A "use cache" directive is a warning, since the function still
// runs, just on every render.
func (b *Builder) checkNextCache() error {
	outAbs, _ := filepath.Abs(b.Cfg.OutDir)
	var errs []error
	var warns []diag.Diagnostic
	_ = filepath.WalkDir(b.Root, func(path string, d os.DirEntry, err error) error {
		if err != nil {
			return nil
		}
		if d.IsDir() {
			if path != b.Root {
				switch name := d.Name(); {
				case strings.HasPrefix(name, "."), name == "node_modules", name == "dist", name == "public", name == "vendor":
					return filepath.SkipDir
				}
			}
			if outAbs != "" && filepath.Clean(path) == filepath.Clean(outAbs) {
				return filepath.SkipDir
			}
			return nil
		}
		if !isSourceFile(path) {
			return nil
		}
		data, err := os.ReadFile(path)
		if err != nil {
			return nil
		}
		src := string(data)
		importsCache, usesDirective := strings.Contains(src, "next/cache"), strings.Contains(src, "use cache")
		if !importsCache && !usesDirective {
			return nil
		}
		rel, _ := filepath.Rel(b.Root, path)
		rel = filepath.ToSlash(rel)
		if importsCache {
			for _, f := range findUnsupportedNextCache(src) {
				line := strings.Split(src, "\n")[f.line-1]
				errs = append(errs, diag.New(rel, f.line, f.col,
					f.name+" from \"next/cache\" is not supported by Krate (cacheLife, cacheTag and the other Next.js caching APIs have no equivalent)",
					nextCacheUnsupportedHints[f.name], line).WithCode(diag.CodeNextCacheUnsupported))
			}
		}
		if usesDirective {
			if loc := useCacheDirectiveRe.FindStringIndex(src); loc != nil {
				warns = append(warns, warnAt(rel, src, ast.Pos{Line: 1 + strings.Count(src[:loc[0]], "\n"), Col: 1}, diag.CodeNextCacheUnsupported,
					"\"use cache\" is not implemented; the function runs on every render instead of being cached",
					"use fetch(url, { next: { revalidate, tags } }) or unstable_cache(fn, keys, { revalidate, tags }), or `export const revalidate` on the page"))
			}
		}
		return nil
	})
	b.printWarningsOnce(warns)
	if len(errs) == 0 {
		return nil
	}
	return errors.Join(errs...)
}
