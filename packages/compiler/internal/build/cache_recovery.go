package build

import (
	"os"
	"path/filepath"
	"strings"
)

// WriteFileAtomic creates .<target>.tmp<decimal random suffix>. Only these
// page/index/sheet writers use pages.lock. Never sweep a different cache.
func cleanPageTemps(dir, ext string) {
	info, err := os.Lstat(dir)
	if err != nil || !info.IsDir() {
		return
	}
	d, err := os.Open(dir)
	if err != nil {
		return
	}
	defer d.Close()
	for {
		names, readErr := d.Readdirnames(512)
		for _, name := range names {
			if !strings.HasPrefix(name, ".") {
				continue
			}
			target, suffix, ok := strings.Cut(name[1:], ".tmp")
			if !ok || !tempSuffix(suffix) {
				continue
			}
			if ext == "" {
				if target != "page-index.json" {
					continue
				}
			} else if ref, ok := strings.CutSuffix(target, ext); !ok || !validDigest(ref) {
				continue
			}
			path := filepath.Join(dir, name)
			if file, err := os.Lstat(path); err == nil && file.Mode().IsRegular() {
				_ = os.Remove(path)
			}
		}
		if readErr != nil {
			return
		}
	}
}

func tempSuffix(s string) bool {
	return s != "" && len(s) <= 10 && strings.Trim(s, "0123456789") == ""
}

// The cache directory itself is locked while an output tree is staged.
// A process exit releases that lock, including a kill before deferred cleanup.
// Ignore unmarked legacy directories, since older builds never took the lock.
const stagePrefix = "previous-v2-"

func lockOutputStage(cache string) *os.File {
	f, err := os.Open(cache)
	if err != nil {
		return nil
	}
	if !lockPageCache(f) {
		f.Close()
		return nil
	}
	entries, _ := f.ReadDir(-1)
	for _, entry := range entries {
		suffix, ok := strings.CutPrefix(entry.Name(), stagePrefix)
		if ok && entry.IsDir() && tempSuffix(suffix) {
			_ = os.RemoveAll(filepath.Join(cache, entry.Name()))
		}
	}
	return f
}
