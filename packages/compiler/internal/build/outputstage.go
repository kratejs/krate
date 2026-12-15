package build

import (
	"os"
	"path/filepath"
	"runtime"
)

// Keep the previous output private until public files have been checked.
// A fresh output tree also prevents retired routes and plugin files leaking
// into the next build. Never stage a symlink or a user-supplied cache path.
func stagePreviousOutput(root, out, public string) (string, func() error) {
	noop := func() error { return nil }
	cache := filepath.Join(root, ".krate", "cache")
	if runtime.GOOS == "windows" || !withinRoot(root, out) || withinRoot(out, cache) ||
		withinRoot(cache, out) || (public != "" && withinRoot(public, cache)) {
		return "", noop
	}
	for _, dir := range []string{filepath.Dir(cache), cache} {
		info, err := os.Lstat(dir)
		if err != nil || !info.IsDir() {
			return "", noop
		}
	}
	lock := lockOutputStage(cache)
	if lock == nil {
		return "", noop
	}
	if info, err := os.Lstat(out); err != nil || !info.IsDir() {
		unlockPageCache(lock)
		return "", noop
	}
	tmp, err := os.MkdirTemp(cache, stagePrefix)
	if err != nil {
		unlockPageCache(lock)
		return "", noop
	}
	old := filepath.Join(tmp, "output")
	if err := os.Rename(out, old); err != nil {
		_ = os.Remove(tmp)
		unlockPageCache(lock)
		return "", noop
	}
	remove := func() error { defer unlockPageCache(lock); return os.RemoveAll(tmp) }
	// When there are no public inputs nothing needs the retired tree.
	// Overlap its removal with compilation, but join even on an early return.
	if info, err := os.Stat(public); err == nil && info.IsDir() {
		if dir, err := os.Open(public); err == nil {
			names, _ := dir.Readdirnames(1)
			dir.Close()
			if len(names) != 0 {
				return old, remove
			}
		}
	}
	done := make(chan error, 1)
	go func() { done <- remove() }()
	return "", func() error { return <-done }
}
