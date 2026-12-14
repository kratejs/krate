package build

import (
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
	// a one-shot build reads its inputs while nothing edits them, and the
	// pages share most of their files.
	perBuild bool
	// built holds the hashes taken this build when perBuild is set ("" for
	// a file that is missing), read without a lock: every page asks for
	// most of them.
	built sync.Map

	dirOnce sync.Once
	mu      sync.Mutex
	memo    map[string]cachedFileHash
	hits    int64
	misses  int64
}

type cachedFileHash struct {
	mtime int64
	size  int64
	hash  string
}

// diskPageEntry is the serialized form of a cached page. Program is
// not stored; quality checks re-parse the source when they need an AST.
type diskPageEntry struct {
	Key         string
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
	CSS           string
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

	Deps        []string
	AssetFiles  map[string]string
	WorkerFiles map[string]string
	WorkerEsm   []string
	DynImports  map[string]string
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
var diskCacheSchema = "9"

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

// Small cached inputs are re-hashed on every lookup: an editor or build step can
// preserve mtime while changing bytes, and a same-size edit would otherwise
// replay a stale page.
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
	sum := sha256.Sum256(data)
	hash := hex.EncodeToString(sum[:])
	c.mu.Lock()
	c.memo[path] = cachedFileHash{mtime: mtime, size: size, hash: hash}
	c.mu.Unlock()
	return hash, true
}

// computeKey hashes (fingerprint + route signature + sorted deps with their
// content hashes). ok=false when any dep is missing.
func (c *buildDiskCache) computeKey(deps []string, routeSig string) (key string, sorted, hashes []string, ok bool) {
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
	h.Write([]byte(c.fingerprint))
	h.Write([]byte{0})
	h.Write([]byte(routeSig))
	h.Write([]byte{0})
	for i := range sorted {
		h.Write([]byte(sorted[i]))
		h.Write([]byte{0})
		h.Write([]byte(hashes[i]))
		h.Write([]byte{0})
	}
	return hex.EncodeToString(h.Sum(nil)), sorted, hashes, true
}

func (c *buildDiskCache) entryPath(page string) string {
	sum := sha256.Sum256([]byte(filepath.ToSlash(page)))
	return filepath.Join(c.pagesDir, hex.EncodeToString(sum[:])+".json")
}

func (c *buildDiskCache) load(page string) (*diskPageEntry, bool) {
	if !c.enabled {
		return nil, false
	}
	data, err := os.ReadFile(c.entryPath(page))
	if err != nil {
		return nil, false
	}
	var e diskPageEntry
	if json.Unmarshal(data, &e) != nil {
		return nil, false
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
	data, err := json.Marshal(e)
	if err != nil {
		return
	}
	tmp := p + ".tmp"
	if os.WriteFile(tmp, data, 0644) == nil {
		_ = os.Rename(tmp, p)
	}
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
	tmp := p + ".tmp"
	if os.WriteFile(tmp, data, 0644) == nil {
		_ = os.Rename(tmp, p)
	}
}
