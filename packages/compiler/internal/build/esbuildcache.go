package build

import (
	"bytes"
	"compress/gzip"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"slices"
	"sort"
	"strconv"
	"sync"
	"sync/atomic"

	"github.com/evanw/esbuild/pkg/api"
)

// esbuildDisk keeps the results of whole-site and server-side esbuild builds
// across production builds (.krate/cache/build/esbuild): the server render
// modules, the page server bundles and their linking, the island chunks. A
// build whose options, plugin state and every file it read are unchanged is
// replayed: its output files are written again and its result returned,
// without running esbuild or its plugins.
//
// The plugins of a build are Go closures, so the caller names what they
// depend on besides files (sig). Everything else is in the key: the options
// (without the plugins, which are named), the call site, the build-wide
// namespace (compiler, config, environment, lockfiles and tsconfig, see
// clientChunkNamespace). The files are the build's metafile inputs, checked
// by content.
type esbuildDisk struct {
	dir string
	ns  string
	// outDir holds files the build itself writes (shims, chunks of earlier
	// steps): they follow from what the keys hold, so they are not inputs.
	outDir string
	hash   func(string) (string, bool)

	used         sync.Map // entry file names this build read or wrote
	usedBlobs    sync.Map // blob names this build read or wrote
	hits, misses atomic.Int64
}

// esbuildEntry is one kept build (gzipped JSON).
type esbuildEntry struct {
	Key    string
	Inputs []string
	Digest string
	// Generated are the inputs in the output directory, written earlier in
	// the build that read them, by content hash. One that exists when the
	// entry is looked up must match; one a later step writes cannot be
	// checked, and follows from what the key holds.
	Generated map[string]string
	Outputs   []esbuildOutput
	Metafile  string
	Warnings  []api.Message
}

// esbuildOutput is one output file. Its contents are kept as a blob of
// their own (blobs/<sha256>), shared by every entry that wrote them.
type esbuildOutput struct {
	Path     string
	Blob     string
	Contents []byte `json:"-"`
}

// blobTmpSeq names the temporary file of each blob write, so builds that
// write the same blob at once do not share one.
var blobTmpSeq atomic.Int64

// esbuildDiskSchema is bumped when an entry's shape or meaning changes.
const esbuildDiskSchema = "2"

// esbuildCache returns the build's esbuild memo, or nil when builds are not
// kept across runs (dev builds, the page cache off).
func (b *Builder) esbuildCache() *esbuildDisk {
	if b.DevMode || b.diskCache == nil || !b.diskCache.enabled {
		return nil
	}
	b.esbuildDiskOnce.Do(func() {
		b.esbuildDisk = &esbuildDisk{
			dir:    filepath.Join(b.diskCache.dir, "esbuild"),
			ns:     b.clientChunkNamespace() + "\x00" + esbuildDiskSchema,
			outDir: b.Cfg.OutDir,
			hash:   b.diskCache.hashFile,
		}
	})
	return b.esbuildDisk
}

// cachedEsbuild is esbuildBuild for a build kept across production builds
// (see esbuildDisk); c nil builds as usual. sig must name everything the
// plugins of opts depend on besides the files the build reads. keep, when
// set, decides whether a successful result may be kept: a caller that reads
// state its plugins collected during the build keeps only results whose
// state a replay (which runs no plugins) would not change.
func cachedEsbuild(c *esbuildDisk, sig string, opts api.BuildOptions, keep func(api.BuildResult) bool) api.BuildResult {
	if c == nil {
		return esbuildBuildFrom(opts, 3, "")
	}
	key, ok := c.key(callerSite(2), sig, opts)
	if !ok {
		return esbuildBuildFrom(opts, 3, "")
	}
	if res, ok := c.replay(key, opts.Write); ok {
		return res
	}
	if os.Getenv("KRATE_DEBUG_ESBUILD_CACHE") != "" {
		fmt.Fprintf(os.Stderr, "esbuild cache miss: %s %s\n", callerSite(2), key[:12])
	}
	wantMeta := opts.Metafile
	opts.Metafile = true
	res := esbuildBuildFrom(opts, 3, "")
	if len(res.Errors) == 0 && (keep == nil || keep(res)) {
		c.store(key, opts.AbsWorkingDir, res)
	}
	if !wantMeta {
		res.Metafile = ""
	}
	return res
}

// key hashes what a build is besides the files it reads; ok is false for
// options that cannot be encoded.
func (c *esbuildDisk) key(site, sig string, opts api.BuildOptions) (string, bool) {
	names := make([]string, len(opts.Plugins))
	for i, p := range opts.Plugins {
		names[i] = p.Name
	}
	// The plugins are Go closures: they are named, and sig stands for them.
	data, err := json.Marshal(struct {
		api.BuildOptions
		Plugins []string
	}{opts, names})
	if err != nil {
		return "", false
	}
	h := sha256.New()
	for _, s := range []string{c.ns, site, sig, string(data)} {
		h.Write([]byte(s))
		h.Write([]byte{0})
	}
	return hex.EncodeToString(h.Sum(nil)), true
}

func (c *esbuildDisk) path(key string) string {
	return filepath.Join(c.dir, key[:32]+".json.gz")
}

// digest hashes paths with their contents now; ok is false when one is
// missing.
func (c *esbuildDisk) digest(paths []string) (string, bool) {
	h := sha256.New()
	for _, p := range paths {
		fh, ok := c.hash(p)
		if !ok {
			return "", false
		}
		h.Write([]byte(p))
		h.Write([]byte{0})
		h.Write([]byte(fh))
		h.Write([]byte{0})
	}
	return hex.EncodeToString(h.Sum(nil)), true
}

func (c *esbuildDisk) replay(key string, write bool) (api.BuildResult, bool) {
	p := c.path(key)
	c.used.Store(filepath.Base(p), true)
	e, ok := c.readEntry(p)
	if !ok || e.Key != key {
		c.misses.Add(1)
		return api.BuildResult{}, false
	}
	if d, ok := c.digest(e.Inputs); !ok || d != e.Digest || !c.generatedFresh(e) {
		if os.Getenv("KRATE_DEBUG_ESBUILD_CACHE") != "" {
			for _, in := range e.Inputs {
				if _, ok := c.hash(in); !ok {
					fmt.Fprintf(os.Stderr, "esbuild cache: input gone: %s\n", in)
				}
			}
			fmt.Fprintf(os.Stderr, "esbuild cache: digest differs (%d inputs)\n", len(e.Inputs))
		}
		c.misses.Add(1)
		return api.BuildResult{}, false
	}
	res := api.BuildResult{Metafile: e.Metafile, Warnings: e.Warnings}
	for _, o := range e.Outputs {
		res.OutputFiles = append(res.OutputFiles, api.OutputFile{Path: o.Path, Contents: o.Contents, Hash: o.Blob[:16]})
		if write {
			if err := writeBuilt(o.Path, o.Contents); err != nil {
				c.misses.Add(1)
				return api.BuildResult{}, false
			}
		}
	}
	c.hits.Add(1)
	return res, true
}

func (c *esbuildDisk) store(key, cwd string, res api.BuildResult) {
	if cwd == "" {
		if wd, err := os.Getwd(); err == nil {
			cwd = wd
		}
	}
	inputs := metafileAllInputs(cwd, res.Metafile)
	gen := c.generatedInputs(inputs)
	inputs = c.existingInputs(inputs)
	sort.Strings(inputs)
	digest, ok := c.digest(inputs)
	if !ok {
		return
	}
	e := esbuildEntry{Key: key, Inputs: inputs, Digest: digest, Generated: gen, Metafile: res.Metafile, Warnings: res.Warnings}
	for _, f := range res.OutputFiles {
		e.Outputs = append(e.Outputs, esbuildOutput{Path: f.Path, Contents: f.Contents})
	}
	c.write(key, &e)
}

// readEntry reads the entry at p with the contents of its outputs.
func (c *esbuildDisk) readEntry(p string) (*esbuildEntry, bool) {
	e, ok := readEsbuildEntry(p)
	if !ok {
		return nil, false
	}
	for i := range e.Outputs {
		o := &e.Outputs[i]
		data, err := os.ReadFile(filepath.Join(c.dir, "blobs", o.Blob))
		if err != nil || len(o.Blob) < 16 {
			return nil, false
		}
		c.usedBlobs.Store(o.Blob, true)
		o.Contents = data
	}
	return e, true
}

func readEsbuildEntry(p string) (*esbuildEntry, bool) {
	f, err := os.Open(p)
	if err != nil {
		return nil, false
	}
	defer f.Close()
	zr, err := gzip.NewReader(f)
	if err != nil {
		return nil, false
	}
	var e esbuildEntry
	if json.NewDecoder(zr).Decode(&e) != nil {
		return nil, false
	}
	return &e, true
}

// prune removes the entries this build did not use: after a full build they
// belong to inputs that no longer exist.
func (c *esbuildDisk) prune() {
	ents, err := os.ReadDir(c.dir)
	if err != nil {
		return
	}
	for _, de := range ents {
		if de.IsDir() {
			continue
		}
		if _, ok := c.used.Load(de.Name()); !ok {
			_ = os.Remove(filepath.Join(c.dir, de.Name()))
		}
	}
	blobs, _ := os.ReadDir(filepath.Join(c.dir, "blobs"))
	for _, de := range blobs {
		if _, ok := c.usedBlobs.Load(de.Name()); !ok {
			_ = os.Remove(filepath.Join(c.dir, "blobs", de.Name()))
		}
	}
}

func (c *esbuildDisk) string() string {
	return strconv.FormatInt(c.hits.Load(), 10) + " hit / " + strconv.FormatInt(c.misses.Load(), 10) + " miss"
}

// stageKey is the key of a whole step kept in the esbuild memo (see
// loadStage): its name and signature in the build's namespace.
func (c *esbuildDisk) stageKey(name, sig string) string {
	h := sha256.New()
	for _, s := range []string{c.ns, "stage", name, sig} {
		h.Write([]byte(s))
		h.Write([]byte{0})
	}
	return hex.EncodeToString(h.Sum(nil))
}

// loadStage returns the kept step of key when every file it read is
// unchanged. Its outputs are not written.
func (c *esbuildDisk) loadStage(key string) (*esbuildEntry, bool) {
	p := c.path(key)
	c.used.Store(filepath.Base(p), true)
	e, ok := c.readEntry(p)
	if !ok || e.Key != key {
		c.misses.Add(1)
		return nil, false
	}
	if d, ok := c.digest(e.Inputs); !ok || d != e.Digest || !c.generatedFresh(e) {
		c.misses.Add(1)
		return nil, false
	}
	c.hits.Add(1)
	return e, true
}

// storeStage keeps a step: the files it read, the files it wrote and what
// else a replay needs (data).
func (c *esbuildDisk) storeStage(key string, inputs []string, outputs []esbuildOutput, data string) {
	gen := c.generatedInputs(inputs)
	inputs = c.existingInputs(inputs)
	sort.Strings(inputs)
	inputs = slices.Compact(inputs)
	digest, ok := c.digest(inputs)
	if !ok {
		return
	}
	c.write(key, &esbuildEntry{Key: key, Inputs: inputs, Digest: digest, Generated: gen, Outputs: outputs, Metafile: data})
}

func (c *esbuildDisk) write(key string, e *esbuildEntry) {
	if os.MkdirAll(filepath.Join(c.dir, "blobs"), 0o755) != nil {
		return
	}
	for i := range e.Outputs {
		o := &e.Outputs[i]
		sum := sha256.Sum256(o.Contents)
		o.Blob = hex.EncodeToString(sum[:])
		c.usedBlobs.Store(o.Blob, true)
		bp := filepath.Join(c.dir, "blobs", o.Blob)
		if _, err := os.Stat(bp); err == nil {
			continue
		}
		tmp := bp + ".tmp" + strconv.Itoa(os.Getpid()) + "-" + strconv.FormatInt(blobTmpSeq.Add(1), 10)
		if os.WriteFile(tmp, o.Contents, 0o644) != nil || os.Rename(tmp, bp) != nil {
			_ = os.Remove(tmp)
			return
		}
	}
	var buf bytes.Buffer
	zw, _ := gzip.NewWriterLevel(&buf, gzip.BestSpeed)
	if json.NewEncoder(zw).Encode(e) != nil || zw.Close() != nil {
		return
	}
	if os.MkdirAll(c.dir, 0o755) != nil {
		return
	}
	p := c.path(key)
	c.used.Store(filepath.Base(p), true)
	tmp := p + ".tmp"
	if os.WriteFile(tmp, buf.Bytes(), 0o644) == nil {
		_ = os.Rename(tmp, p)
	}
}

// existingInputs keeps the absolute paths of files that exist outside the
// output directory: a metafile also names the stand-ins of generated modules
// (batched entries, plugin namespaces), which are not files an edit can
// change (see stampFiles and stampInputs).
func (c *esbuildDisk) existingInputs(paths []string) []string {
	out := make([]string, 0, len(paths))
	for _, p := range paths {
		if !filepath.IsAbs(p) || (c.outDir != "" && isWithin(p, c.outDir)) {
			continue
		}
		if fi, err := os.Stat(p); err == nil && !fi.IsDir() {
			out = append(out, p)
		}
	}
	return out
}

// generatedInputs hashes the inputs in the output directory.
func (c *esbuildDisk) generatedInputs(paths []string) map[string]string {
	var out map[string]string
	for _, p := range paths {
		if c.outDir == "" || !filepath.IsAbs(p) || !isWithin(p, c.outDir) {
			continue
		}
		data, err := os.ReadFile(p)
		if err != nil {
			continue
		}
		if out == nil {
			out = map[string]string{}
		}
		sum := sha256.Sum256(data)
		out[p] = hex.EncodeToString(sum[:])
	}
	return out
}

// generatedFresh reports whether every generated input of e that exists now
// has the content it had.
func (c *esbuildDisk) generatedFresh(e *esbuildEntry) bool {
	for p, want := range e.Generated {
		data, err := os.ReadFile(p)
		if err != nil {
			continue
		}
		sum := sha256.Sum256(data)
		if hex.EncodeToString(sum[:]) != want {
			return false
		}
	}
	return true
}
