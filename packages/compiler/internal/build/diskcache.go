package build

import (
	"bytes"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"sort"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"

	"github.com/kratejs/krate/packages/compiler/internal/diag"
	"github.com/kratejs/krate/packages/compiler/internal/fsutil"
	"github.com/kratejs/krate/packages/compiler/internal/jsvalue"
	"github.com/kratejs/krate/packages/compiler/internal/renderer"
	"github.com/kratejs/krate/packages/compiler/internal/resolver"
	krateversion "github.com/kratejs/krate/packages/compiler/internal/version"
)

// buildDiskCache persists per-page build outputs across runs so a rebuild with
// unchanged inputs can skip bundling + compilation + emit entirely.
// A page is keyed by a fingerprint of its transitive input files (source,
// imports, layouts, loading, CSS, assets), the build config, the codegen'd
// content hash, and the compiler version. When every input's content hash is
// unchanged the cached PageResult is replayed (its side effects - hydration JS,
// asset copies, worker/chunk registration, dep graph - are re-applied) and the
// page pipeline is skipped.
type buildDiskCache struct {
	dir           string
	pagesDir      string
	cfgHash       string
	contentHash   string
	envHash       string
	staticRuntime bool
	fingerprint   string
	enabled       bool
	// resolution is projectResolutionStamp; locked reports a lockfile, which
	// stands for every installed package file (see keyDeps).
	resolution string
	locked     bool
	realPaths  sync.Map

	// perBuild trusts a file's hash for the rest of the build once taken:
	// one-shot and full watcher builds share most inputs across pages.
	perBuild bool
	// built holds the hashes taken this build when perBuild is set ("" for
	// a file that is missing), read without a lock: every page asks for
	// most of them.
	built sync.Map

	dirOnce sync.Once
	mu      sync.Mutex
	memo    map[string]cachedFileHash
	parsed  map[string]string
	hits    int64
	misses  int64

	// Page inputs can change while the rendered bytes stay identical. Keep
	// their keys in one small index, separate from the reusable page bodies.
	indexMu     sync.Mutex
	writer      *os.File
	triedWriter bool
	indexStamp  [sha256.Size]byte
	index       map[string]pageRecord
	dirty       bool
	sheets      sync.Map // verified SHA-256 -> stylesheet, for this build only
}

type pageRecord struct {
	Key    string
	Digest [sha256.Size]byte
	live   bool // visited in this build only, never serialized
}

type cachedFileHash struct {
	mayReadContent bool
	mtime          int64
	size           int64
	hash           string
}

// diskPageEntry is the serialized form of a cached page. Program is
// not stored; quality checks re-parse the source when they need an AST.
type diskPageEntry struct {
	Key         string `json:"-"`
	OutName     string
	HTML        string
	HeadHTML    string
	ScriptHTML  string
	StyleHTML   string
	HydrationJS string
	// RuntimeRefs keeps a recorded empty set distinct from nil (not
	// recorded), so a replay decides runtime features as the cold build did.
	RuntimeRefs []string
	JSFile      string
	JSBytes     []byte
	// MapBytes is the page script's source map of a dev build.
	MapBytes []byte
	// SharedScopes are the component templates the page script calls; the
	// shared chunks are rebuilt from them on every build.
	SharedScopes []renderer.SharedScope
	// VendorEntries are the shared vendor entries the page script reads;
	// their chunks are rebuilt on every build too.
	VendorEntries []vendorEntryRef
	CSS           string `json:",omitempty"`
	CSSRef        string `json:",omitempty"`
	HasJS         bool
	HasCSS        bool
	// HasCSSSignals records whether the page emitted CSS-signal rules. It drives
	// the per-variant stylesheet split and the UA sibling documents, so a cache
	// replay without it would silently skip them.
	HasCSSSignals bool
	IsErrorPage   bool
	UsedCSS       []string
	UsedFuncs     []string
	LoadingHTML   string
	Mode          int
	Revalidate    int
	Lang          string
	SourcePath    string

	DynamicParams     bool
	StaticOnly        bool
	IsDynamicTemplate bool

	// Warnings are the page's build warnings, replayed on a cache hit.
	Warnings []diag.Diagnostic

	ContentScope *pageContentScope `json:",omitempty"`
	Deps         []string
	AssetFiles   map[string]string
	LayoutAssets map[string]string `json:",omitempty"`
	WorkerFiles  map[string]string
	WorkerEsm    []string
	DynImports   map[string]string
	// IslandEntries are the island chunk entries of the page; a replay
	// registers them so the site-wide island bundle still contains them.
	IslandEntries []islandEntry

	// What a request-time page hands the server bundle, prerender and
	// manifest passes.
	Regions           []Region
	GoBaked           map[string]string
	ServerPage        bool
	Prerender         bool
	PrerenderRequired bool
	PrerenderSeedISR  bool
	ServerExports     []ServerExport
	MetadataSegments  []metaSegment
	MetadataPageFiles string
	ClientBoundaries  []ClientBoundary
	ServerActions     bool
	ComposedLayouts   []string
	IslandStubs       *islandServerStubs
	// ChunkBoundaries are every boundary whose chunk check the page waited
	// for (its own and its layouts'). A replay asks for their chunks again,
	// which registers their island entries the way the build did.
	ChunkBoundaries []ClientBoundary
	// LazyFiles are the lazy chunk files written next to the page script,
	// by name.
	LazyFiles map[string]string
	// IslandLoader records that the page wrote the island loader chunk.
	IslandLoader bool
	// Params are the params of a generateStaticParams page.
	Params map[string]string
}

// diskCacheEnabled reports whether the cross-run page cache is active. It is
// disabled by KRATE_NO_BUILD_CACHE, when a native plugin has per-page hooks,
// and when any community (JS/TS) plugin is configured - we can't statically
// prove it lacks per-page hooks, so page output could not be replayed faithfully.
func diskCacheEnabled(sourcemap, hasPerPageHooks, hasCommunityPlugins bool) bool {
	if os.Getenv("KRATE_NO_BUILD_CACHE") != "" {
		return false
	}
	_ = sourcemap
	if hasPerPageHooks || hasCommunityPlugins {
		return false
	}
	return true
}

func newBuildDiskCache(root, cfgHash string, enabled bool) *buildDiskCache {
	c := &buildDiskCache{
		dir:     filepath.Join(root, ".krate", "cache", "build"),
		cfgHash: cfgHash,
		enabled: enabled,
		memo:    map[string]cachedFileHash{},
	}
	c.pagesDir = filepath.Join(c.dir, "pages")
	c.fingerprint = c.fingerprintFor("")
	return c
}

// setContentHash folds the codegen'd content-collection hash into the
// fingerprint so content edits invalidate cached pages.
func (c *buildDiskCache) setContentHash(contentHash string) {
	c.mu.Lock()
	c.contentHash = contentHash
	c.fingerprint = c.fingerprintFor(contentHash)
	c.mu.Unlock()
}

// setStaticRuntime folds into the fingerprint whether page scripts call the
// runtime entry points without probing, which the installed runtime decides.
func (c *buildDiskCache) setStaticRuntime(static bool) {
	c.mu.Lock()
	c.staticRuntime = static
	c.fingerprint = c.fingerprintFor(c.contentHash)
	c.mu.Unlock()
}

// setResolution folds the lockfiles, package.json and tsconfig files into the
// fingerprint.
func (c *buildDiskCache) setResolution(root string) {
	stamp, locked := projectResolutionStamp(root)
	c.mu.Lock()
	c.resolution, c.locked = stamp, locked
	c.fingerprint = c.fingerprintFor(c.contentHash)
	c.mu.Unlock()
}

// keyDeps drops from deps the files of installed packages when a lockfile
// pins them: the lockfile is in the fingerprint, and a page's module graph
// holds thousands of them. A workspace package or a linked one resolves
// outside node_modules and stays a dependency.
func (c *buildDiskCache) keyDeps(deps []string) []string {
	if !c.locked {
		return deps
	}
	out := make([]string, 0, len(deps))
	for _, d := range deps {
		real, ok := c.realPaths.Load(d)
		if !ok {
			r, err := filepath.EvalSymlinks(d)
			if err != nil {
				r = d
			}
			c.realPaths.Store(d, r)
			real = r
		}
		if strings.Contains(filepath.ToSlash(real.(string)), "/node_modules/") {
			continue
		}
		out = append(out, d)
	}
	return out
}

// setEnvHash folds the environment values that are baked into pages (the
// KRATE_PUBLIC_ values, the mode and the .env files) into the fingerprint, so
// changing one rebuilds the pages instead of replaying output built with the
// old value.
func (c *buildDiskCache) setEnvHash(envHash string) {
	c.mu.Lock()
	c.envHash = envHash
	c.fingerprint = c.fingerprintFor(c.contentHash)
	c.mu.Unlock()
}

// diskCacheSchema is bumped whenever the shape or the semantics of cached page
// output change (e.g. new emit passes such as DCE or source maps) so entries
// written by an older pipeline can never be replayed.
var diskCacheSchema = "15"

var (
	buildStampOnce  sync.Once
	buildStampValue string
)

type compilerStampDisk struct {
	Exe   string `json:"exe"`
	Size  int64  `json:"size"`
	Mtime int64  `json:"mtime"`
	Hash  string `json:"hash"`
}

func compilerStampCachePath() string {
	dir, err := os.UserCacheDir()
	if err != nil || dir == "" {
		dir = os.TempDir()
	}
	return filepath.Join(dir, "krate", "compiler-stamp.json")
}

// compilerBuildStamp identifies the running compiler by the content hash of its
// own executable. Unlike the embedded semantic version - which is "dev" for
// every unstamped local `go build` - this changes the moment the compiler is
// rebuilt, so a development binary can never replay output produced by a
// different compiler, while identical binaries (repeat builds, released
// compilers, the same binary copied between paths) still share cache entries.
// The hash is memoized by (exe, size, mtime) in the user cache dir so warm
// builds avoid re-hashing the ~80 MB binary on every CLI invocation.
func compilerBuildStamp() string {
	buildStampOnce.Do(func() {
		if exe, err := os.Executable(); err == nil {
			if fi, serr := os.Stat(exe); serr == nil {
				cachePath := compilerStampCachePath()
				if raw, rerr := os.ReadFile(cachePath); rerr == nil {
					var cached compilerStampDisk
					if json.Unmarshal(raw, &cached) == nil &&
						cached.Exe == exe &&
						cached.Size == fi.Size() &&
						cached.Mtime == fi.ModTime().UnixNano() &&
						cached.Hash != "" {
						buildStampValue = cached.Hash
						return
					}
				}
				if data, rerr := os.ReadFile(exe); rerr == nil {
					sum := sha256.Sum256(data)
					buildStampValue = hex.EncodeToString(sum[:])
					if raw, merr := json.Marshal(compilerStampDisk{
						Exe:   exe,
						Size:  fi.Size(),
						Mtime: fi.ModTime().UnixNano(),
						Hash:  buildStampValue,
					}); merr == nil {
						_ = os.MkdirAll(filepath.Dir(cachePath), 0755)
						_ = os.WriteFile(cachePath, raw, 0644)
					}
				}
			}
		}
		if buildStampValue == "" {
			buildStampValue = krateversion.Value
		}
	})
	return buildStampValue
}

// fingerprintFor is the build-wide cache namespace: compiler build stamp +
// cache schema + the resolved config + the content-collection hash.
func (c *buildDiskCache) fingerprintFor(contentHash string) string {
	// A page can bake the build clock (new Date(), Date.now()); the instant
	// SOURCE_DATE_EPOCH names is part of what it was built from.
	epoch := ""
	if t, ok := jsvalue.SourceDateEpoch(); ok {
		epoch = strconv.FormatInt(t.Unix(), 10)
	}
	sum := sha256.Sum256([]byte(compilerBuildStamp() + "\x00" + diskCacheSchema + "\x00" + c.cfgHash + "\x00" + contentHash + "\x00" + epoch + "\x00" + c.envHash + "\x00" + c.resolution + "\x00" + strconv.FormatBool(c.staticRuntime)))
	return hex.EncodeToString(sum[:])
}

// Large inputs share a hash across pages of one build. Never carry it
// across builds: an editor can replace the file while preserving size and mtime.
const diskCacheVerifyLimit = 512 << 10

func (c *buildDiskCache) hashFile(path string) (string, bool) {
	if c.perBuild {
		if v, ok := c.built.Load(path); ok {
			h := v.(string)
			return h, h != ""
		}
		h, ok := c.hashFileChecked(path)
		c.built.Store(path, h)
		return h, ok
	}
	return c.hashFileChecked(path)
}

func (c *buildDiskCache) hashFileChecked(path string) (string, bool) {
	s := resolver.StatPath(path)
	if !s.Exists || s.IsDir {
		return "", false
	}
	mtime, size := s.Mtime.UnixNano(), s.Size
	c.mu.Lock()
	if h, ok := c.memo[path]; ok && h.mtime == mtime && h.size == size && (c.perBuild || size > diskCacheVerifyLimit) {
		c.mu.Unlock()
		return h.hash, true
	}
	c.mu.Unlock()

	data, err := os.ReadFile(path)
	if err != nil {
		return "", false
	}
	hash := cacheDigest(data)
	mayRead := false
	switch strings.ToLower(filepath.Ext(path)) {
	case ".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs", ".mts", ".cts", ".mdx":
		mayRead = bytes.Contains(data, []byte("getCollection")) ||
			bytes.Contains(data, []byte("krate/content")) || bytes.Contains(data, []byte(`\u`))
	}
	c.mu.Lock()
	c.memo[path] = cachedFileHash{mtime: mtime, size: size, hash: hash,
		mayReadContent: mayRead,
	}
	c.mu.Unlock()
	return hash, true
}

// recordInputs gathers the digests from the actual reads, including
// cached imports. Mixed versions cannot safely be replayed under one key.
func (c *buildDiskCache) recordInputs(inputs map[string]string) {
	c.mu.Lock()
	defer c.mu.Unlock()
	if c.parsed == nil {
		c.parsed = make(map[string]string)
	}
	for path, digest := range inputs {
		if prev, ok := c.parsed[path]; ok && prev != digest {
			digest = ""
		}
		c.parsed[path] = digest
	}
}

func (c *buildDiskCache) matchesInputs(paths, hashes []string) bool {
	c.mu.Lock()
	defer c.mu.Unlock()
	for i, path := range paths {
		if digest, ok := c.parsed[path]; ok && digest != hashes[i] {
			return false
		}
	}
	return true
}

// computeKey hashes (fingerprint + route signature + sorted deps with their
// content hashes). ok=false when any dep is missing.
func (c *buildDiskCache) computeKey(deps []string, routeSig string) (key string, sorted, hashes []string, ok bool) {
	return c.computeKeyWith(deps, routeSig, c.fingerprint, "", "")
}

// Preserve the file digests for publication checks even when a page only
// reads a projection of the generated collections module.
func (c *buildDiskCache) computeKeyWith(deps []string, routeSig, fingerprint, module, expected string) (key string, sorted, hashes []string, ok bool) {
	sorted = append([]string(nil), deps...)
	sort.Strings(sorted)
	hashes = make([]string, len(sorted))
	for i, d := range sorted {
		h, good := c.hashFile(d)
		if !good {
			return "", nil, nil, false
		}
		hashes[i] = h
	}
	h := sha256.New()
	h.Write([]byte(fingerprint))
	h.Write([]byte{0})
	h.Write([]byte(routeSig))
	h.Write([]byte{0})
	for i := range sorted {
		h.Write([]byte(sorted[i]))
		h.Write([]byte{0})
		if sorted[i] == module && module != "" {
			if hashes[i] != expected {
				return "", nil, nil, false
			}
			// The page fingerprint already includes the selected entries.
			h.Write([]byte("projected"))
		} else {
			h.Write([]byte(hashes[i]))
		}
		h.Write([]byte{0})
	}
	return hex.EncodeToString(h.Sum(nil)), sorted, hashes, true
}

func (c *buildDiskCache) entryPath(page string) string {
	sum := sha256.Sum256([]byte(filepath.ToSlash(page)))
	return filepath.Join(c.pagesDir, hex.EncodeToString(sum[:])+".json")
}

// Bind the full input key and the page identity to the serialized output.
// A racing writer or interrupted build may leave an index from one build
// and page bytes from another. Such a pair is always a miss.
func pageDigest(name, key string, data []byte) [sha256.Size]byte {
	h := sha256.New()
	h.Write([]byte(name))
	h.Write([]byte{0})
	h.Write([]byte(key))
	h.Write([]byte{0})
	h.Write(data)
	var out [sha256.Size]byte
	h.Sum(out[:0])
	return out
}

func (c *buildDiskCache) readIndexLocked() {
	if c.index != nil {
		return
	}
	data, err := os.ReadFile(filepath.Join(c.dir, "page-index.json"))
	c.indexStamp = sha256.Sum256(data)
	if err != nil || json.Unmarshal(data, &c.index) != nil || c.index == nil {
		c.index = make(map[string]pageRecord)
	}
}

// Hold a single nonblocking writer lock until the index and its bodies
// are published. A second build can still read verified entries and run
// normally. It must not prune a concurrent build's pages or shared CSS.
// The OS releases the lock if the compiler exits before finishPages.
func (c *buildDiskCache) beginPageWrite() bool {
	c.indexMu.Lock()
	defer c.indexMu.Unlock()
	if c.triedWriter {
		return c.writer != nil
	}
	c.triedWriter = true
	f, err := os.OpenFile(filepath.Join(c.dir, "pages.lock"), os.O_CREATE|os.O_RDWR, 0600)
	if err != nil {
		return false
	}
	if !lockPageCache(f) {
		f.Close()
		return false
	}
	// Another build may have completed between our first read and this lock.
	if c.index != nil {
		data, err := os.ReadFile(filepath.Join(c.dir, "page-index.json"))
		if (err != nil && !os.IsNotExist(err)) || sha256.Sum256(data) != c.indexStamp {
			unlockPageCache(f)
			return false
		}
	}
	// The exclusive page writer owns all three publication paths.
	cleanPageTemps(c.dir, "")
	cleanPageTemps(c.pagesDir, ".json")
	cleanPageTemps(filepath.Join(c.dir, "css"), ".css")
	c.writer = f
	return true
}

// Called after the page workers finish, including on partial dev builds.
func (c *buildDiskCache) finishPages() {
	if c == nil {
		return
	}
	c.mu.Lock()
	clear(c.memo)
	clear(c.parsed)
	c.mu.Unlock()
	c.built.Clear()
	c.perBuild = false
	c.indexMu.Lock()
	defer c.indexMu.Unlock()
	if c.dirty {
		if data, err := json.Marshal(c.index); err == nil {
			_ = fsutil.WriteFileAtomic(filepath.Join(c.dir, "page-index.json"), data, 0644)
		}
	}
	if c.writer != nil {
		// A concurrently starting child can hold a copy of the descriptor
		// until exec. Explicitly unlock before closing our copy.
		unlockPageCache(c.writer)
	}
	c.writer, c.triedWriter = nil, false
	c.index, c.dirty = nil, false
	c.sheets.Clear()
}

const sharedSheetThreshold = 4096

func cacheDigest(data []byte) string {
	sum := sha256.Sum256(data)
	return hex.EncodeToString(sum[:])
}

func validDigest(ref string) bool {
	if len(ref) != 2*sha256.Size {
		return false
	}
	_, err := hex.DecodeString(ref)
	return err == nil
}

func (c *buildDiskCache) loadSheet(ref string) (string, bool) {
	if !validDigest(ref) {
		return "", false
	}
	if cached, ok := c.sheets.Load(ref); ok {
		return cached.(string), true
	}
	data, err := os.ReadFile(filepath.Join(c.dir, "css", ref+".css"))
	if err != nil || cacheDigest(data) != ref {
		return "", false
	}
	cached, _ := c.sheets.LoadOrStore(ref, string(data))
	return cached.(string), true
}

// Only a successful full build has visited every page and shared sheet.
// Other caches also use pagesDir. Only retire bodies owned by old records
// whose names and exact contents still match the index.
func (c *buildDiskCache) prunePages() {
	if c == nil || !c.enabled || !c.beginPageWrite() {
		return
	}
	c.indexMu.Lock()
	c.readIndexLocked()
	var pages *os.Root
	if info, err := os.Lstat(c.pagesDir); err == nil && info.IsDir() {
		pages, _ = os.OpenRoot(c.pagesDir)
		if pages != nil {
			defer pages.Close()
		}
	}
	for name, record := range c.index {
		if !record.live {
			if pages != nil {
				removeRetiredPage(pages, name, record)
			}
			delete(c.index, name)
			c.dirty = true
		}
	}
	c.indexMu.Unlock()

	dir := filepath.Join(c.dir, "css")
	if info, err := os.Lstat(dir); err != nil || !info.IsDir() {
		return
	}
	entries, _ := os.ReadDir(dir)
	for _, e := range entries {
		ref, ok := strings.CutSuffix(e.Name(), ".css")
		if !ok || !validDigest(ref) || !e.Type().IsRegular() {
			continue
		}
		if _, live := c.sheets.Load(ref); !live {
			_ = os.Remove(filepath.Join(dir, e.Name()))
		}
	}
}

func removeRetiredPage(dir *os.Root, name string, record pageRecord) {
	ref, ok := strings.CutSuffix(name, ".json")
	if !ok || !validDigest(ref) || ref != strings.ToLower(ref) {
		return
	}
	info, err := dir.Lstat(name)
	if err != nil || !info.Mode().IsRegular() {
		return
	}
	data, err := dir.ReadFile(name)
	if err == nil && pageDigest(name, record.Key, data) == record.Digest {
		_ = dir.Remove(name)
	}
}

func (c *buildDiskCache) load(page string) (*diskPageEntry, bool) {
	if !c.enabled {
		return nil, false
	}
	path := c.entryPath(page)
	name := filepath.Base(path)
	c.indexMu.Lock()
	c.readIndexLocked()
	record, ok := c.index[name]
	if ok && !record.live {
		record.live = true
		c.index[name] = record
	}
	c.indexMu.Unlock()
	if !ok {
		return nil, false
	}
	data, err := os.ReadFile(path)
	if err != nil || pageDigest(name, record.Key, data) != record.Digest {
		return nil, false
	}
	var e diskPageEntry
	if json.Unmarshal(data, &e) != nil {
		return nil, false
	}
	e.Key = record.Key
	if e.CSSRef != "" {
		e.CSS, ok = c.loadSheet(e.CSSRef)
		if !ok {
			return nil, false
		}
	}
	return &e, true
}

func (c *buildDiskCache) save(page string, e *diskPageEntry) {
	if !c.enabled {
		return
	}
	p := c.entryPath(page)
	c.dirOnce.Do(func() {
		_ = os.MkdirAll(c.pagesDir, 0755)
		writeCacheStamp(c.dir)
	})
	if !c.beginPageWrite() {
		return
	}
	body := *e
	body.CSSRef = ""
	if len(body.CSS) >= sharedSheetThreshold {
		ref := cacheDigest([]byte(body.CSS))
		if _, ok := c.sheets.Load(ref); !ok {
			if fsutil.WriteFileIfChanged(filepath.Join(c.dir, "css", ref+".css"), []byte(body.CSS), 0644) != nil {
				return
			}
			c.sheets.Store(ref, body.CSS)
		}
		body.CSS, body.CSSRef = "", ref
	}
	data, err := json.Marshal(&body)
	if err != nil || fsutil.WriteFileIfChanged(p, data, 0644) != nil {
		return
	}
	name := filepath.Base(p)
	record := pageRecord{Key: e.Key, Digest: pageDigest(name, e.Key, data), live: true}
	c.indexMu.Lock()
	defer c.indexMu.Unlock()
	c.readIndexLocked()
	if old, ok := c.index[name]; !ok || old.Key != record.Key || old.Digest != record.Digest {
		c.dirty = true
	}
	c.index[name] = record
}

// stats returns cache hit/miss counts for the profile report.
func (c *buildDiskCache) stats() (hits, misses int64) {
	return atomic.LoadInt64(&c.hits), atomic.LoadInt64(&c.misses)
}

func (c *buildDiskCache) markHit()  { atomic.AddInt64(&c.hits, 1) }
func (c *buildDiskCache) markMiss() { atomic.AddInt64(&c.misses, 1) }
func (c *buildDiskCache) string() string {
	h, m := c.stats()
	return fmt.Sprintf("%d hit / %d miss", h, m)
}

// loadJSON reads the entry id of a cached step other than a page into v.
func (c *buildDiskCache) loadJSON(id string, v any) bool {
	if !c.enabled {
		return false
	}
	data, err := os.ReadFile(c.entryPath(id))
	if err != nil {
		return false
	}
	return json.Unmarshal(data, v) == nil
}

// saveJSON writes v as the entry id.
func (c *buildDiskCache) saveJSON(id string, v any) {
	if !c.enabled {
		return
	}
	p := c.entryPath(id)
	c.dirOnce.Do(func() {
		_ = os.MkdirAll(c.pagesDir, 0755)
		writeCacheStamp(c.dir)
	})
	data, err := json.Marshal(v)
	if err != nil {
		return
	}
	_ = fsutil.WriteFileIfChanged(p, data, 0644)
}
