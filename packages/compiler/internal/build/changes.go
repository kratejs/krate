package build

import (
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"io"
	"io/fs"
	"os"
	"path/filepath"
	"runtime"
	"sort"
	"strings"
	"sync"

	"github.com/kratejs/krate/packages/compiler/internal/fsutil"
)

// changeReport is <outDir>/.krate/changes.json: what a production build added,
// changed or removed compared with the previous build of the same outDir.
// Deploy tooling reads it to decide whether to restart `krate serve`.
type changeReport struct {
	Version         int      `json:"version"`
	Baseline        bool     `json:"baseline"`
	OutDir          string   `json:"outDir"`
	Added           []string `json:"added"`
	Changed         []string `json:"changed"`
	Removed         []string `json:"removed"`
	Unchanged       int      `json:"unchanged"`
	StartupChanged  bool     `json:"startupChanged"`
	StartupFiles    []string `json:"startupFiles"`
	RestartRequired bool     `json:"restartRequired"`
}

// changeState is the persisted hash state, kept outside outDir because
// BuildAll deletes outDir first. Outputs is keyed by outDir relative to root.
type changeState struct {
	Version int                          `json:"version"`
	Outputs map[string]map[string]string `json:"outputs"`
}

const changesFileName = "changes.json"

// rootServerFiles are the project-root .krate entries that serve loads at
// startup (middleware, actions, instrumentation, API route tables, the Go API
// host and the scriptc server). A trailing slash marks a directory. Files serve
// writes itself (api-server*.mjs) and build-only data (cache, types, gen) are
// left out.
var rootServerFiles = []string{
	"actions/",
	"middleware.js",
	"middleware.json",
	"api-routes.json",
	"instrumentation.mjs",
	"api-scriptc.json",
	"api-scriptc-server",
	"api-scriptc-server.exe",
	"api-scriptc/",
	"goapi-routes.json",
	"goapi-server",
	"goapi-server.exe",
}

// isStartupFile reports whether a changed file is one serve loads once at
// startup, so a running server must be restarted to see it. rel is relative to
// the project root, outRel is the outDir relative to the root. Everything under
// <outDir>/.krate (manifests, route tables, server and API bundles) and the
// legacy root-level manifests count, as do the rootServerFiles. All other
// output files are static: still indexed at startup, but not code.
func isStartupFile(rel, outRel string) bool {
	if !strings.HasPrefix(rel, outRel+"/") {
		return true // only root server files live outside outDir
	}
	sub := rel[len(outRel)+1:]
	return strings.HasPrefix(sub, ".krate/") || sub == "manifest.json" || sub == "server-manifest.json"
}

// hashOutputs hashes every output file the report covers, keyed by path
// relative to root with forward slashes. Symlinks are hashed by target and
// never followed.
func hashOutputs(root, outDir string) (map[string]string, error) {
	var paths []string
	add := func(dir string, skip func(rel string) bool) error {
		return filepath.WalkDir(dir, func(p string, d fs.DirEntry, err error) error {
			if err != nil {
				if os.IsNotExist(err) {
					return nil
				}
				return err
			}
			rel, rerr := filepath.Rel(root, p)
			if rerr != nil {
				return nil
			}
			rel = filepath.ToSlash(rel)
			if skip != nil && skip(rel) {
				if d.IsDir() {
					return filepath.SkipDir
				}
				return nil
			}
			if !d.IsDir() {
				paths = append(paths, rel)
			}
			return nil
		})
	}
	outRel := outRelPath(root, outDir)
	skip := func(rel string) bool {
		return rel == outRel+"/.krate/"+changesFileName || rel == outRel+"/.krate/cache"
	}
	if err := add(outDir, skip); err != nil {
		return nil, err
	}
	for _, e := range rootServerFiles {
		p := filepath.Join(root, ".krate", strings.TrimSuffix(e, "/"))
		if strings.HasSuffix(e, "/") {
			if err := add(p, nil); err != nil {
				return nil, err
			}
		} else if _, err := os.Lstat(p); err == nil {
			rel, _ := filepath.Rel(root, p)
			paths = append(paths, filepath.ToSlash(rel))
		}
	}
	paths = dedupeSorted(paths)

	out := make(map[string]string, len(paths))
	var mu sync.Mutex
	var wg sync.WaitGroup
	jobs := make(chan string)
	workers := min(max(runtime.GOMAXPROCS(0), 2), 8)
	for i := 0; i < workers; i++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			buf := make([]byte, 128<<10)
			for rel := range jobs {
				sum, ok := hashOne(filepath.Join(root, filepath.FromSlash(rel)), buf)
				if !ok {
					continue
				}
				mu.Lock()
				out[rel] = sum
				mu.Unlock()
			}
		}()
	}
	for _, p := range paths {
		jobs <- p
	}
	close(jobs)
	wg.Wait()
	return out, nil
}

func dedupeSorted(in []string) []string {
	sort.Strings(in)
	out := in[:0]
	for i, s := range in {
		if i == 0 || s != in[i-1] {
			out = append(out, s)
		}
	}
	return out
}

// hashOne returns the sha256 of a regular file, or of the link text for a
// symlink. Files that vanish or cannot be read are skipped.
func hashOne(path string, buf []byte) (string, bool) {
	fi, err := os.Lstat(path)
	if err != nil {
		return "", false
	}
	h := sha256.New()
	switch {
	case fi.Mode()&os.ModeSymlink != 0:
		target, err := os.Readlink(path)
		if err != nil {
			return "", false
		}
		h.Write([]byte("symlink:" + target))
	case fi.Mode().IsRegular():
		f, err := os.Open(path)
		if err != nil {
			return "", false
		}
		_, err = io.CopyBuffer(h, f, buf)
		f.Close()
		if err != nil {
			return "", false
		}
	default:
		return "", false
	}
	return hex.EncodeToString(h.Sum(nil)), true
}

func outRelPath(root, outDir string) string {
	rel, err := filepath.Rel(root, outDir)
	if err != nil {
		rel = outDir
	}
	return filepath.ToSlash(rel)
}

// diffOutputs builds the report from the previous state (nil for a baseline)
// and the current hashes.
func diffOutputs(outRel string, prev, cur map[string]string) *changeReport {
	r := &changeReport{
		Version:      1,
		Baseline:     prev == nil,
		OutDir:       outRel,
		Added:        []string{},
		Changed:      []string{},
		Removed:      []string{},
		StartupFiles: []string{},
	}
	for p, h := range cur {
		old, ok := prev[p]
		switch {
		case !ok:
			r.Added = append(r.Added, p)
		case old != h:
			r.Changed = append(r.Changed, p)
		default:
			r.Unchanged++
		}
	}
	for p := range prev {
		if _, ok := cur[p]; !ok {
			r.Removed = append(r.Removed, p)
		}
	}
	sort.Strings(r.Added)
	sort.Strings(r.Changed)
	sort.Strings(r.Removed)
	for _, list := range [][]string{r.Added, r.Changed, r.Removed} {
		for _, p := range list {
			if isStartupFile(p, outRel) {
				r.StartupFiles = append(r.StartupFiles, p)
			}
		}
	}
	sort.Strings(r.StartupFiles)
	r.StartupChanged = len(r.StartupFiles) > 0
	r.RestartRequired = len(r.Added)+len(r.Changed)+len(r.Removed) > 0
	return r
}

func changeStatePath(root string) string {
	return filepath.Join(root, ".krate", "cache", "build", "outputs.json")
}

func loadChangeState(root string) *changeState {
	st := &changeState{Version: 1, Outputs: map[string]map[string]string{}}
	data, err := os.ReadFile(changeStatePath(root))
	if err != nil {
		return st
	}
	var got changeState
	if json.Unmarshal(data, &got) != nil || got.Version != 1 || got.Outputs == nil {
		return st
	}
	return &got
}

// writeChangeReport writes <outDir>/.krate/changes.json after a successful
// production build. Failures are warnings only.
func (b *Builder) writeChangeReport() {
	if b.DevMode {
		return
	}
	if err := b.writeChangeReportErr(); err != nil {
		fmt.Fprintf(b.stderr(), "  %sWarning: change report failed:%s %v\n", cYellow, cReset, err)
	}
}

func (b *Builder) writeChangeReportErr() error {
	stop := b.phase("build:change-report")
	defer stop()
	outRel := outRelPath(b.Root, b.Cfg.OutDir)
	cur, err := hashOutputs(b.Root, b.Cfg.OutDir)
	if err != nil {
		return err
	}
	st := loadChangeState(b.Root)
	report := diffOutputs(outRel, st.Outputs[outRel], cur)

	data, err := json.MarshalIndent(report, "", "  ")
	if err != nil {
		return err
	}
	data = append(data, '\n')
	if err := fsutil.WriteFileAtomic(filepath.Join(b.Cfg.OutDir, ".krate", changesFileName), data, 0o644); err != nil {
		return err
	}
	st.Outputs[outRel] = cur
	stData, err := json.Marshal(st)
	if err != nil {
		return err
	}
	if err := fsutil.WriteFileAtomic(changeStatePath(b.Root), stData, 0o644); err != nil {
		return err
	}
	if b.Prof.Enabled() || b.Verbose {
		note := "no restart needed"
		if report.RestartRequired {
			note = "restart required"
		}
		fmt.Fprintf(b.stderr(), "  changes: %d added, %d changed, %d removed (%s)\n",
			len(report.Added), len(report.Changed), len(report.Removed), note)
	}
	return nil
}
