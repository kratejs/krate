package plugin

import (
	"context"
	"fmt"
	"hash/fnv"
	"os"
	"os/exec"
	"path/filepath"
	"sort"
	"strconv"
	"strings"
	"time"

	"github.com/kratejs/krate/packages/compiler/internal/config"
)

// pagefindTimeout bounds the Pagefind indexing subprocess. Pagefind is opt-in
// and only runs on production builds; the hook itself allows more headroom (see
// afterBuildHookTimeout), so this can be generous.
const pagefindTimeout = 4 * time.Minute

// afterBuild runs site-wide post-build work. Today this is the opt-in Pagefind
// indexer: Pagefind indexes built HTML, so it must run after every page has been
// written. Any failure is a warning (the client falls back to docfind/JSON) -
// Pagefind is an enhancement, never a hard build requirement.
func (p *DocsPlugin) afterBuild(ctx *BuildResultHookCtx) error {
	cfg, ok := ctx.Config.(*config.Config)
	if !ok {
		return nil
	}
	opts := parseDocsOptions(cfg)
	if opts == nil {
		return nil
	}

	enabled, engine, _ := searchConfig(opts)
	if !enabled || engine != "pagefind" || ctx.DevMode {
		return nil
	}

	// Pagefind is a native binary distributed via npm and is invoked with npx,
	// so it needs Node at build time. Warn early with an actionable message
	// rather than letting the subprocess fail with a less specific error.
	if _, err := exec.LookPath("npx"); err != nil {
		fmt.Fprintln(os.Stderr, "  Docs search warning: pagefind requires Node.js (npx not found on PATH); install Node or set search.engine to \"docfind\" (falling back to JSON search)")
		return nil
	}

	// Skip the (slow, subprocess-spawning) indexer when the indexable content
	// is unchanged since the last successful run. Pagefind indexes the rendered
	// docs content, so a content-input hash is a sound staleness signal.
	contentDir := opts.ContentDir
	if contentDir == "" {
		contentDir = "src/content/docs"
	}
	hashFile := filepath.Join(ctx.Root, ".krate", "cache", "pagefind.hash")
	bundleCache := filepath.Join(ctx.Root, ".krate", "cache", "pagefind-bundle")
	pfOpts := pagefindOptions(opts)
	inHash := pagefindInputHash(ctx.Root, contentDir, pfOpts)
	if pagefindUpToDate(hashFile, inHash, ctx.OutDir, pfOpts) {
		return nil
	}
	if restoreCachedPagefind(hashFile, inHash, bundleCache, ctx.OutDir, pfOpts) {
		return nil
	}

	if err := runPagefind(ctx.Root, ctx.OutDir, pfOpts); err != nil {
		fmt.Fprintf(os.Stderr, "  Docs search warning: pagefind: %v (falling back to JSON search)\n", err)
		return nil
	}
	saveCachedPagefind(bundleCache, ctx.OutDir, pfOpts)
	if err := os.MkdirAll(filepath.Dir(hashFile), 0755); err == nil {
		_ = os.WriteFile(hashFile, []byte(inHash), 0644)
	}
	return nil
}

func pagefindSubdir(opts PagefindOptions) string {
	if opts.OutputSubdir == "" {
		return "pagefind"
	}
	return opts.OutputSubdir
}

// restoreCachedPagefind copies a previously built pagefind index from
// .krate/cache/pagefind-bundle into outDir when the content hash matches, so
// clean-dist warm builds skip spawning npx pagefind.
func restoreCachedPagefind(hashFile, inHash, bundleCache, outDir string, opts PagefindOptions) bool {
	data, err := os.ReadFile(hashFile)
	if err != nil || strings.TrimSpace(string(data)) != inHash {
		return false
	}
	for _, name := range []string{"pagefind.js", "pagefind-entry.json"} {
		if _, err := os.Stat(filepath.Join(bundleCache, name)); err != nil {
			return false
		}
	}
	dst := filepath.Join(outDir, pagefindSubdir(opts))
	if err := copyDirTree(bundleCache, dst); err != nil {
		return false
	}
	return true
}

func saveCachedPagefind(bundleCache, outDir string, opts PagefindOptions) {
	src := filepath.Join(outDir, pagefindSubdir(opts))
	tmp := bundleCache + ".tmp"
	_ = os.RemoveAll(tmp)
	if err := copyDirTree(src, tmp); err != nil {
		_ = os.RemoveAll(tmp)
		return
	}
	_ = os.RemoveAll(bundleCache)
	_ = os.Rename(tmp, bundleCache)
}

func copyDirTree(src, dst string) error {
	return filepath.WalkDir(src, func(path string, d os.DirEntry, err error) error {
		if err != nil {
			return err
		}
		rel, err := filepath.Rel(src, path)
		if err != nil {
			return err
		}
		target := filepath.Join(dst, rel)
		if d.IsDir() {
			return os.MkdirAll(target, 0755)
		}
		data, err := os.ReadFile(path)
		if err != nil {
			return err
		}
		if err := os.MkdirAll(filepath.Dir(target), 0755); err != nil {
			return err
		}
		return os.WriteFile(target, data, 0644)
	})
}

// pagefindUpToDate reports whether the last run still describes outDir: the
// recorded input hash matches and the index it produced exists there. A wiped
// or fresh output directory has no index, so the indexer must run again even
// when the content did not change.
func pagefindUpToDate(hashFile, inHash, outDir string, opts PagefindOptions) bool {
	data, err := os.ReadFile(hashFile)
	if err != nil || strings.TrimSpace(string(data)) != inHash {
		return false
	}
	subdir := opts.OutputSubdir
	if subdir == "" {
		subdir = "pagefind"
	}
	for _, name := range []string{"pagefind.js", "pagefind-entry.json"} {
		if _, err := os.Stat(filepath.Join(outDir, subdir, name)); err != nil {
			return false
		}
	}
	return true
}

// pagefindInputHash hashes the (path, size, mtime) of every file under the docs
// content directory plus the indexer options. Any content or option change
// alters the hash and re-runs the indexer.
func pagefindInputHash(root, contentDir string, opts PagefindOptions) string {
	dir := contentDir
	if !filepath.IsAbs(dir) {
		dir = filepath.Join(root, dir)
	}
	var files []string
	_ = filepath.Walk(dir, func(p string, info os.FileInfo, err error) error {
		if err != nil || info == nil || info.IsDir() {
			return nil
		}
		files = append(files, p)
		return nil
	})
	sort.Strings(files)
	h := fnv.New64a()
	fmt.Fprintf(h, "%q\n", pagefindArgs("", opts))
	for _, f := range files {
		info, err := os.Stat(f)
		if err != nil {
			continue
		}
		fmt.Fprintf(h, "%s\x00%d\x00%d\n", f, info.Size(), info.ModTime().UnixNano())
	}
	return strconv.FormatUint(h.Sum64(), 16)
}

// runPagefind runs `npx pagefind` over the built site, writing the bundle to the
// configured output subdirectory. Pagefind is a native binary distributed via
// npm; if npx/Node/network is unavailable the error is surfaced to the caller,
// which downgrades it to a warning.
func runPagefind(root, outDir string, opts PagefindOptions) error {
	args := pagefindArgs(outDir, opts)

	ctx, cancel := context.WithTimeout(context.Background(), pagefindTimeout)
	defer cancel()

	cmd := exec.CommandContext(ctx, "npx", args...)
	cmd.Dir = root
	out, err := cmd.CombinedOutput()
	if err != nil {
		msg := strings.TrimSpace(string(out))
		if msg != "" {
			return fmt.Errorf("%w: %s", err, lastLine(msg))
		}
		return err
	}
	return nil
}

// pagefindArgs builds the argument vector for `npx`, i.e. everything after
// "npx". It always requests the pinned-major Pagefind CLI and points it at the
// built site.
func pagefindArgs(outDir string, opts PagefindOptions) []string {
	subdir := opts.OutputSubdir
	if subdir == "" {
		subdir = "pagefind"
	}
	args := []string{"--yes", "pagefind", "--site", outDir, "--output-subdir", subdir}
	if len(opts.ExcludeSelectors) > 0 {
		args = append(args, "--exclude-selectors", strings.Join(opts.ExcludeSelectors, ", "))
	}
	if opts.IncludeCharacters != "" {
		args = append(args, "--include-characters", opts.IncludeCharacters)
	}
	if opts.ForceLanguage != "" {
		args = append(args, "--force-language", opts.ForceLanguage)
	}
	if opts.Verbose {
		args = append(args, "--verbose")
	}
	return args
}

// lastLine returns the final non-empty line of s, used to keep multi-line
// subprocess output from flooding the build log.
func lastLine(s string) string {
	lines := strings.Split(s, "\n")
	for i := len(lines) - 1; i >= 0; i-- {
		if l := strings.TrimSpace(lines[i]); l != "" {
			return l
		}
	}
	return ""
}
