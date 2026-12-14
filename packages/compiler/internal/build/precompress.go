package build

import (
	"bytes"
	"compress/gzip"
	"crypto/sha256"
	"encoding/hex"
	"io/fs"
	"os"
	"path/filepath"
	"runtime"
	"sort"
	"strconv"
	"strings"
	"sync"
	"time"

	"github.com/andybalholm/brotli"

	"github.com/kratejs/krate/packages/compiler/internal/fsutil"
)

// precompressMinSize is the smallest asset worth precompressing; below it the
// compressed sibling is often no smaller than the source, so it is skipped.
const precompressMinSize = 1024

// precompressibleExts lists extensions that benefit from compression. Already
// compressed formats (images, fonts, wasm, archives) are excluded.
var precompressibleExts = map[string]bool{
	".html": true, ".htm": true, ".css": true, ".js": true, ".mjs": true,
	".cjs": true, ".json": true, ".map": true, ".svg": true, ".xml": true,
	".txt": true, ".webmanifest": true, ".rss": true, ".atom": true,
}

// brotliScriptLevel is the level of scripts and stylesheets: they are most of
// what a page transfers and are cached immutably, so the slowest level pays
// off (about 7% smaller than level 6).
const brotliScriptLevel = 11

// brotliLevel is the level of markup and data. Level 10 is 8% smaller than
// level 6 on HTML at about a third of level 11's cost (which is 10.5%), so
// sites with thousands of pages keep a reasonable build time.
const brotliLevel = 10

// brotliFallbackLevel is also tried for scripts and stylesheets, since the
// maximum level loses on some highly repetitive input; the smaller output is
// kept. Markup and data always compress best at the maximum, so they skip it.
const brotliFallbackLevel = 6

// brotliLevelFor returns the brotli level for a file.
func brotliLevelFor(path string) int {
	switch strings.ToLower(filepath.Ext(path)) {
	case ".js", ".mjs", ".cjs", ".css":
		return brotliScriptLevel
	}
	return brotliLevel
}

// PrecompressOutput writes `.br` and/or `.gz` siblings for compressible assets
// under outDir. It is idempotent: a sibling at least as new as its source is
// kept, so dev/watch rebuilds only recompress changed files. Returns the number
// of siblings written.
func PrecompressOutput(outDir string, brotliOn, gzipOn bool) (int, error) {
	return precompressOutput(outDir, brotliOn, gzipOn, nil)
}

// precompressOutput is PrecompressOutput with a cache of encoded files (nil
// for none).
func precompressOutput(outDir string, brotliOn, gzipOn bool, cache *precompressCache) (int, error) {
	if !brotliOn && !gzipOn {
		return 0, nil
	}

	type job struct {
		path string
		mod  time.Time
		size int64
	}
	var jobs []job
	err := filepath.WalkDir(outDir, func(p string, d fs.DirEntry, err error) error {
		if err != nil {
			return err
		}
		if d.IsDir() {
			return nil
		}
		if isUnderKrateDir(outDir, p) {
			// Internal build artifacts (.krate/server-bundles, server-renderer,
			// manifest, ...) are not served as static assets.
			return nil
		}
		if !precompressibleExts[strings.ToLower(filepath.Ext(p))] {
			return nil
		}
		info, err := d.Info()
		if err != nil {
			return err
		}
		if info.Size() < precompressMinSize {
			return nil
		}
		jobs = append(jobs, job{p, info.ModTime(), info.Size()})
		return nil
	})
	if err != nil {
		return 0, err
	}
	if len(jobs) == 0 {
		return 0, nil
	}
	// Largest first: the slowest encodes start early instead of trailing.
	sort.SliceStable(jobs, func(i, j int) bool { return jobs[i].size > jobs[j].size })

	var (
		wg       sync.WaitGroup
		mu       sync.Mutex
		written  int
		firstErr error
	)
	ch := make(chan job)
	workers := min(len(jobs), runtime.GOMAXPROCS(0))
	if brotliOn {
		// Each high-quality Brotli writer holds a 64 MiB search tree.
		workers = min(workers, 8)
	}
	for w := 0; w < workers; w++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			var worker compressionWorker
			for j := range ch {
				n, err := worker.precompressFile(j.path, j.mod, brotliOn, gzipOn, cache)
				mu.Lock()
				written += n
				if err != nil && firstErr == nil {
					firstErr = err
				}
				mu.Unlock()
			}
		}()
	}
	for _, j := range jobs {
		ch <- j
	}
	close(ch)
	wg.Wait()

	return written, firstErr
}

// A worker reuses one high-quality encoder until the level changes. It is
// private to a goroutine and released when the current build finishes.
type compressionWorker struct {
	level  int
	writer *brotli.Writer
}

// precompressFile writes the compressed siblings for one file.
func (w *compressionWorker) precompressFile(path string, srcMod time.Time, brotliOn, gzipOn bool, cache *precompressCache) (int, error) {
	data, err := os.ReadFile(path)
	if err != nil {
		return 0, err
	}
	written := 0
	if brotliOn {
		enc := func(b []byte) ([]byte, error) { return w.brotliCompressFor(path, b) }
		ok, err := writePrecompressedSibling(path+".br", data, srcMod, cache.encoder(brotliTag(path), enc))
		if err != nil {
			return written, err
		}
		if ok {
			written++
		}
	}
	if gzipOn {
		ok, err := writePrecompressedSibling(path+".gz", data, srcMod, cache.encoder("gz9", gzipCompress))
		if err != nil {
			return written, err
		}
		if ok {
			written++
		}
	}
	return written, nil
}

// writePrecompressedSibling encodes data and writes it to dst unless dst is
// already current. It reports whether a file was written; an encoding that does
// not shrink the source is skipped.
func writePrecompressedSibling(dst string, data []byte, srcMod time.Time, encode func([]byte) ([]byte, error)) (bool, error) {
	if fi, err := os.Stat(dst); err == nil && !fi.ModTime().Before(srcMod) {
		return false, nil
	}
	out, err := encode(data)
	if err != nil {
		return false, err
	}
	if len(out) >= len(data) {
		return false, nil
	}
	if err := fsutil.WriteFileAtomic(dst, out, 0644); err != nil {
		return false, err
	}
	return true, nil
}

// isUnderKrateDir reports whether p is inside a `.krate` directory (a path
// segment equal to ".krate") anywhere under outDir.
func isUnderKrateDir(outDir, p string) bool {
	rel, err := filepath.Rel(outDir, p)
	if err != nil {
		return false
	}
	for _, seg := range strings.Split(filepath.ToSlash(rel), "/") {
		if seg == ".krate" {
			return true
		}
	}
	return false
}

// brotliCompressFor encodes a file at its level. A script or stylesheet is also
// encoded at the fallback level and the smaller result is kept.
func brotliCompressFor(path string, data []byte) ([]byte, error) {
	var worker compressionWorker
	return worker.brotliCompressFor(path, data)
}

func (w *compressionWorker) brotliCompressFor(path string, data []byte) ([]byte, error) {
	level := brotliLevelFor(path)
	if w.writer == nil || w.level != level {
		w.writer = brotli.NewWriterLevel(nil, level)
		w.level = level
	}
	out, err := encodeBrotli(w.writer, data)
	if err != nil || level == brotliFallbackLevel {
		return out, err
	}
	switch strings.ToLower(filepath.Ext(path)) {
	case ".js", ".mjs", ".cjs", ".css":
	default:
		return out, nil
	}
	if base, err := brotliCompressLevel(data, brotliFallbackLevel); err == nil && len(base) < len(out) {
		return base, nil
	}
	return out, nil
}

func brotliCompressLevel(data []byte, level int) ([]byte, error) {
	return encodeBrotli(brotli.NewWriterLevel(nil, level), data)
}

func encodeBrotli(w *brotli.Writer, data []byte) ([]byte, error) {
	var buf bytes.Buffer
	w.Reset(&buf)
	if _, err := w.Write(data); err != nil {
		return nil, err
	}
	if err := w.Close(); err != nil {
		return nil, err
	}
	return buf.Bytes(), nil
}

func gzipCompress(data []byte) ([]byte, error) {
	var buf bytes.Buffer
	w, err := gzip.NewWriterLevel(&buf, gzip.BestCompression)
	if err != nil {
		return nil, err
	}
	if _, err := w.Write(data); err != nil {
		return nil, err
	}
	if err := w.Close(); err != nil {
		return nil, err
	}
	return buf.Bytes(), nil
}

// brotliTag names the brotli settings brotliCompressFor uses for path.
func brotliTag(path string) string {
	tag := "br" + strconv.Itoa(brotliLevelFor(path))
	switch strings.ToLower(filepath.Ext(path)) {
	case ".js", ".mjs", ".cjs", ".css":
		tag += "f" + strconv.Itoa(brotliFallbackLevel)
	}
	return tag
}

// precompressCache keeps encoded files across production builds
// (.krate/cache/precompress), by the content they encode and the encoder
// settings: a build rewrites every output file, so without it each build
// encodes every asset again at the slow brotli levels, though most of them
// did not change. The entries a build did not use are removed (prune).
type precompressCache struct {
	dir string

	mu   sync.Mutex
	used map[string]bool
}

func newPrecompressCache(dir string) *precompressCache {
	return &precompressCache{dir: dir, used: map[string]bool{}}
}

// noShrink is stored for a file the encoder does not shrink.
var noShrink = []byte("krate:no-shrink")

// encoder wraps encode with the cache. An entry is the encoded bytes, or
// noShrink when the encoding was not smaller (the caller then skips it).
func (c *precompressCache) encoder(tag string, encode func([]byte) ([]byte, error)) func([]byte) ([]byte, error) {
	if c == nil {
		return encode
	}
	return func(data []byte) ([]byte, error) {
		sum := sha256.Sum256(data)
		name := hex.EncodeToString(sum[:]) + "." + tag
		p := filepath.Join(c.dir, name[:2], name)
		c.mu.Lock()
		c.used[name] = true
		c.mu.Unlock()
		if out, err := os.ReadFile(p); err == nil {
			if bytes.Equal(out, noShrink) {
				return data, nil
			}
			return out, nil
		}
		out, err := encode(data)
		if err != nil {
			return nil, err
		}
		keep := out
		if len(out) >= len(data) {
			keep = noShrink
		}
		if os.MkdirAll(filepath.Dir(p), 0755) == nil {
			_ = fsutil.WriteFileAtomic(p, keep, 0644)
		}
		return out, nil
	}
}

// prune removes the entries this build did not use.
func (c *precompressCache) prune() {
	if c == nil {
		return
	}
	c.mu.Lock()
	defer c.mu.Unlock()
	dirs, err := os.ReadDir(c.dir)
	if err != nil {
		return
	}
	for _, d := range dirs {
		if !d.IsDir() {
			continue
		}
		sub := filepath.Join(c.dir, d.Name())
		files, err := os.ReadDir(sub)
		if err != nil {
			continue
		}
		left := 0
		for _, f := range files {
			if c.used[f.Name()] {
				left++
				continue
			}
			_ = os.Remove(filepath.Join(sub, f.Name()))
		}
		if left == 0 {
			_ = os.Remove(sub)
		}
	}
}
