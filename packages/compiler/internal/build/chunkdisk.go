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
	"strings"
	"sync"
	"sync/atomic"
)

// clientChunkDisk keeps the check builds of client chunks across production
// builds (.krate/cache/build/chunks). A check build bundles a "use client"
// module with its whole import graph to learn what the page needs from it
// (whether it holds state, which files it reads, the chunk text the CSS scan
// reads); on a large app they are most of a build's esbuild work, and pages
// wait for them. A chunk whose request and every file its check read are
// unchanged is replayed instead of built again.
//
// An entry is valid for one namespace (the page cache's fingerprint: compiler,
// config, environment and content, plus what the check builds read besides
// the files: client defines, server actions, lockfiles and tsconfig) and for
// the content hashes of the files its build read.
type clientChunkDisk struct {
	dir string
	ns  string

	mu sync.Mutex
	// hashes memoizes file content hashes for this build: the chunks share
	// most of their inputs.
	hashes map[string]string
	// replayed holds the keys replayed this build (their entries are current).
	replayed map[string]bool
	// loaded holds the entries read this build, by request (*chunkLoad).
	loaded sync.Map
	// installed reports a root-relative path that is a file of an installed
	// package pinned by a lockfile; nil checks every file.
	installed func(rel string) bool

	hits, misses atomic.Int64
}

// diskChunk is one chunk check on disk (gzipped JSON). Paths are relative
// to the project root.
type diskChunk struct {
	NS  string
	Key string
	// ForSig is the request this entry answers; Entry and ResolveDir are
	// the request that was checked. They differ when pages ask for one key
	// with different entries: the build checks a key once, as the first
	// page asked, and gives every request of it that result.
	ForSig     string
	Entry      string
	ResolveDir string
	Name       string
	Stateful   bool
	Inputs     []string
	// Text is the chunk text the CSS scan of static pages reads. It is kept
	// only when a page read it (Textless otherwise): most chunks belong to
	// request-time pages, and the texts are large.
	Text     string `json:",omitempty"`
	Textless bool   `json:",omitempty"`
	// Split holds the facts of a check made in a code-split batch whose exact
	// check never ran (see splitChunkFacts).
	Split *diskSplitFacts `json:",omitempty"`
	// Read is every file the check build read; Digest hashes them with their
	// contents when the entry was written.
	Read   []string
	Digest string
}

type diskSplitFacts struct {
	StatefulSure bool
	OwnInputs    []string
	OwnText      string `json:",omitempty"`
}

// chunkDiskSchema is bumped when the shape or meaning of a chunk entry
// changes.
const chunkDiskSchema = "3"

// clientChunkCache returns the build's chunk cache, or nil when chunks are not
// kept across builds (dev builds keep them in memory; see clientChunkReusable).
func (b *Builder) clientChunkCache() *clientChunkDisk {
	if b.DevMode || b.diskCache == nil || !b.diskCache.enabled {
		return nil
	}
	b.chunkDiskOnce.Do(func() {
		b.chunkDisk = &clientChunkDisk{
			dir:      filepath.Join(b.diskCache.dir, "chunks"),
			ns:       b.clientChunkNamespace(),
			hashes:   map[string]string{},
			replayed: map[string]bool{},
		}
		if dc := b.diskCache; dc.locked {
			root := b.Root
			b.chunkDisk.installed = func(rel string) bool {
				if !strings.Contains(rel, "node_modules/") {
					return false
				}
				return len(dc.keyDeps([]string{filepath.Join(root, filepath.FromSlash(rel))})) == 0
			}
		}
	})
	return b.chunkDisk
}

// clientChunkNamespace is what every chunk check depends on besides its own
// request and the files it read.
func (b *Builder) clientChunkNamespace() string {
	h := sha256.New()
	write := func(s string) {
		h.Write([]byte(s))
		h.Write([]byte{0})
	}
	b.diskCache.mu.Lock()
	write(b.diskCache.fingerprint)
	b.diskCache.mu.Unlock()
	write(chunkDiskSchema)
	write(strconv.FormatBool(b.shouldMinifyJS()))
	write(strconv.FormatBool(b.noClientChunkSplit))
	write(b.Cfg.BaseURLPath())
	defs := b.clientEnvDefines()
	keys := make([]string, 0, len(defs))
	for k := range defs {
		keys = append(keys, k)
	}
	sort.Strings(keys)
	for _, k := range keys {
		write(k + "=" + defs[k])
	}
	// Server action modules are served to the check builds as generated
	// stubs (their ids and exports), not read as files.
	acts := b.actionModules()
	paths := make([]string, 0, len(acts))
	for p := range acts {
		paths = append(paths, p)
	}
	sort.Strings(paths)
	for _, p := range paths {
		names := make([]string, 0, len(acts[p]))
		for n := range acts[p] {
			names = append(names, n)
		}
		sort.Strings(names)
		write(p)
		for _, n := range names {
			write(n + "=" + acts[p][n])
		}
	}
	stamp, _ := projectResolutionStamp(b.Root)
	write(stamp)
	return hex.EncodeToString(h.Sum(nil))
}

// lockfileNames are the files that pin the installed packages.
var lockfileNames = []string{"pnpm-lock.yaml", "package-lock.json", "yarn.lock", "bun.lock", "bun.lockb"}

// projectResolutionStamp hashes what resolves an import without being a
// module the build loads: the installed packages (their lockfile) and the
// TypeScript path aliases, in root and every directory above it. locked
// reports whether a lockfile was found.
func projectResolutionStamp(root string) (stamp string, locked bool) {
	h := sha256.New()
	for dir := root; ; {
		for _, name := range append(append([]string(nil), lockfileNames...), "tsconfig.json", "jsconfig.json", "package.json") {
			if data, err := os.ReadFile(filepath.Join(dir, name)); err == nil {
				sum := sha256.Sum256(data)
				h.Write([]byte(name + ":" + hex.EncodeToString(sum[:])))
				h.Write([]byte{0})
				if slices.Contains(lockfileNames, name) {
					locked = true
				}
			}
		}
		parent := filepath.Dir(dir)
		if parent == dir {
			break
		}
		dir = parent
	}
	return hex.EncodeToString(h.Sum(nil)), locked
}

func (c *clientChunkDisk) path(sig string) string {
	sum := sha256.Sum256([]byte(sig))
	return filepath.Join(c.dir, hex.EncodeToString(sum[:16])+".json.gz")
}

// digest hashes the files of read (relative to root) with their contents
// now; ok is false when one of them is missing.
func (c *clientChunkDisk) digest(root string, read []string) (string, bool) {
	h := sha256.New()
	for _, rel := range read {
		// The namespace holds the lockfile, which stands for the files of
		// the installed packages (see buildDiskCache.keyDeps).
		if c.installed != nil && c.installed(rel) {
			continue
		}
		fh, ok := c.hash(filepath.Join(root, filepath.FromSlash(rel)))
		if !ok {
			return "", false
		}
		h.Write([]byte(rel))
		h.Write([]byte{0})
		h.Write([]byte(fh))
		h.Write([]byte{0})
	}
	return hex.EncodeToString(h.Sum(nil)), true
}

// hash is the content hash of a file, once per build.
func (c *clientChunkDisk) hash(path string) (string, bool) {
	c.mu.Lock()
	h, ok := c.hashes[path]
	c.mu.Unlock()
	if ok {
		return h, h != ""
	}
	data, err := os.ReadFile(path)
	if err == nil {
		sum := sha256.Sum256(data)
		h = hex.EncodeToString(sum[:])
	}
	c.mu.Lock()
	c.hashes[path] = h
	c.mu.Unlock()
	return h, h != ""
}

// load returns the stored check of r when it is still current.
func (c *clientChunkDisk) load(root string, r clientChunkReq) (*diskChunk, bool) {
	// The pages of a build ask for the same chunks: each entry is read and
	// checked once.
	sig := clientChunkSig(r)
	v, _ := c.loaded.LoadOrStore(sig, &chunkLoad{})
	l := v.(*chunkLoad)
	l.once.Do(func() { l.e, l.ok = c.loadOnce(root, r, sig) })
	if !l.ok {
		c.misses.Add(1)
		return nil, false
	}
	e := l.e
	c.hits.Add(1)
	c.mu.Lock()
	c.replayed[r.key] = true
	c.mu.Unlock()
	return e, true
}

// chunkLoad is the outcome of reading and checking one entry.
type chunkLoad struct {
	once sync.Once
	e    *diskChunk
	ok   bool
}

func (c *clientChunkDisk) loadOnce(root string, r clientChunkReq, sig string) (*diskChunk, bool) {
	e, ok := readGzipJSON[diskChunk](c.path(sig))
	if !ok || e.NS != c.ns || e.Key != r.key || e.ForSig != sig || len(e.Read) == 0 {
		return nil, false
	}
	if d, ok := c.digest(root, e.Read); !ok || d != e.Digest {
		return nil, false
	}
	return e, true
}

// wasReplayed reports whether this build replayed the check of key.
func (c *clientChunkDisk) wasReplayed(key string) bool {
	if c == nil {
		return false
	}
	c.mu.Lock()
	defer c.mu.Unlock()
	return c.replayed[key]
}

// replayClientChunkLocked registers a stored check with the build as
// recordClientChunkFacts registers a fresh one. The caller holds
// clientChunkMu.
func (b *Builder) replayClientChunkLocked(asked clientChunkReq, e *diskChunk) clientChunkInfo {
	r := clientChunkReq{key: asked.key, resolveDir: b.absList([]string{e.ResolveDir})[0], entry: e.Entry}
	src := clientChunkSource(r.entry)
	b.setIslandEntries("client-boundary\x00"+r.key, []islandEntry{{Name: e.Name, Source: src, ResolveDir: r.resolveDir, Boundary: true}})
	info := clientChunkInfo{url: b.islandEntryURL(e.Name), stateful: e.Stateful, inputs: b.absSet(e.Inputs), req: r, read: b.absList(e.Read), textless: e.Textless}
	if e.Split != nil {
		info.split = &splitChunkFacts{req: r, statefulSure: e.Split.StatefulSure, ownInputs: b.absSet(e.Split.OwnInputs), ownText: e.Split.OwnText}
	} else if e.Textless {
		// The exact check the text comes from (stateful is exact already).
		info.split = &splitChunkFacts{req: r, statefulSure: true, ownInputs: info.inputs}
	}
	if b.clientChunkText == nil {
		b.clientChunkText = map[string]string{}
	}
	b.clientChunkText[info.url] = e.Text
	if b.clientChunks == nil {
		b.clientChunks = map[string]clientChunkInfo{}
	}
	b.clientChunks[r.key] = info
	return info
}

// saveClientChunks writes the checks this build made (the replayed ones are
// on disk already). A chunk of a split batch whose exact check ran is stored
// with the exact facts, so the next build needs no check at all.
func (b *Builder) saveClientChunks() {
	c := b.clientChunkCache()
	if c == nil {
		return
	}
	b.clientChunkMu.Lock()
	type item struct {
		key  string
		info clientChunkInfo
		text string
		sigs []string
	}
	var items []item
	for key, info := range b.clientChunks {
		c.mu.Lock()
		done := c.replayed[key]
		c.mu.Unlock()
		read := b.chunkTextRead[info.url]
		// A replayed entry is on disk already, unless it had no text and a
		// page needed it: the exact check that gave the text is kept.
		if (done && !(info.textless && read)) || info.req.key == "" || len(info.read) == 0 {
			continue
		}
		text := b.clientChunkText[info.url]
		if f := info.split; f != nil {
			f.mu.Lock()
			if f.done && f.err == nil && f.exact.url != "" {
				info = f.exact
				text = f.text
			}
			f.mu.Unlock()
		}
		if !read {
			text = ""
		}
		sigs := []string{clientChunkSig(info.req)}
		for sig := range b.chunkSigs[key] {
			if sig != sigs[0] {
				sigs = append(sigs, sig)
			}
		}
		items = append(items, item{key, info, text, sigs})
	}
	b.clientChunkMu.Unlock()
	if len(items) == 0 {
		return
	}
	if err := os.MkdirAll(c.dir, 0755); err != nil {
		return
	}
	for _, it := range items {
		info := it.info
		e := diskChunk{NS: c.ns, Key: it.key, Entry: info.req.entry, ResolveDir: b.relList([]string{info.req.resolveDir})[0], Name: islandEntryNameOf(info.url), Stateful: info.stateful, Inputs: b.relList(sortedKeys(info.inputs)), Text: it.text, Textless: it.text == ""}
		if f := info.split; f != nil {
			e.Split = &diskSplitFacts{StatefulSure: f.statefulSure, OwnInputs: b.relList(sortedKeys(f.ownInputs))}
			if !e.Textless {
				e.Split.OwnText = f.ownText
			}
		}
		e.Read = b.relList(info.read)
		sort.Strings(e.Read)
		d, ok := c.digest(b.Root, e.Read)
		if !ok || e.Name == "" {
			continue
		}
		e.Digest = d
		for _, sig := range it.sigs {
			e.ForSig = sig
			writeGzipJSON(c.path(sig), e)
		}
	}
}

// relList and absList convert paths between absolute and relative to the
// project root (slash-separated), as chunk entries store them.
func (b *Builder) relList(paths []string) []string {
	out := make([]string, 0, len(paths))
	for _, p := range paths {
		if rel, err := filepath.Rel(b.Root, p); err == nil {
			out = append(out, filepath.ToSlash(rel))
		} else {
			out = append(out, filepath.ToSlash(p))
		}
	}
	return out
}

func (b *Builder) absList(rels []string) []string {
	out := make([]string, len(rels))
	for i, r := range rels {
		out[i] = filepath.Clean(filepath.Join(b.Root, filepath.FromSlash(r)))
	}
	return out
}

func (b *Builder) absSet(rels []string) map[string]bool {
	return trueSet(b.absList(rels))
}

// readGzipJSON reads a gzipped JSON file.
func readGzipJSON[T any](path string) (*T, bool) {
	f, err := os.Open(path)
	if err != nil {
		return nil, false
	}
	defer f.Close()
	zr, err := gzip.NewReader(f)
	if err != nil {
		return nil, false
	}
	var v T
	if json.NewDecoder(zr).Decode(&v) != nil {
		return nil, false
	}
	return &v, true
}

// writeGzipJSON writes v as gzipped JSON, atomically.
func writeGzipJSON(path string, v any) {
	var buf bytes.Buffer
	zw, _ := gzip.NewWriterLevel(&buf, gzip.BestSpeed)
	if json.NewEncoder(zw).Encode(v) != nil || zw.Close() != nil {
		return
	}
	tmp := fmt.Sprintf("%s.%d.tmp", path, os.Getpid())
	if os.WriteFile(tmp, buf.Bytes(), 0644) == nil {
		_ = os.Rename(tmp, path)
	}
}

// islandEntryNameOf is the entry name in an island entry URL
// (".../chunks/<name>.js").
func islandEntryNameOf(url string) string {
	base := filepath.Base(filepath.FromSlash(url))
	if filepath.Ext(base) != ".js" {
		return ""
	}
	return base[:len(base)-3]
}
