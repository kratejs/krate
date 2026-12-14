package build

import (
	"crypto/sha256"
	"encoding/hex"
	"io"
	"os"
	"path/filepath"
	"sort"
)

// DevConfigSnapshot records the settings before the CLI reads them. The
// watcher starts after the initial build, so a subscription-time baseline
// alone would silently lose an edit made during startup.
type DevConfigSnapshot map[string]devFileStamp

type devFileStamp struct {
	mode   os.FileMode
	digest string
}

// CaptureDevConfig records only root files that can trigger a restart.
// Retain digests, never the contents of environment files.
func CaptureDevConfig(root string) DevConfigSnapshot {
	entries, err := os.ReadDir(root)
	if err != nil {
		return nil
	}
	inputs := make(DevConfigSnapshot)
	for _, e := range entries {
		path := filepath.Join(root, e.Name())
		if name := restartTrigger(root, path); name != "" {
			inputs[name] = devFileFingerprint(path)
		}
	}
	return inputs
}

func devFileFingerprint(path string) devFileStamp {
	info, err := os.Stat(path)
	if err != nil || !info.Mode().IsRegular() {
		return devFileStamp{}
	}
	f, err := os.Open(path)
	if err != nil {
		return devFileStamp{}
	}
	defer f.Close()
	h := sha256.New()
	n, err := io.Copy(h, io.LimitReader(f, info.Size()+1))
	if err != nil || n != info.Size() {
		return devFileStamp{}
	}
	return devFileStamp{info.Mode(), hex.EncodeToString(h.Sum(nil))}
}

// Compare after debounce, not on the first rename of an atomic save. Watch
// registration and overflow recovery pass no hints and check for lost edits.
// Unreadable inputs never suppress a real notification.
func (s DevConfigSnapshot) changes(next DevConfigSnapshot, hints []string) []string {
	if s == nil || next == nil {
		return uniqueStrings(hints)
	}
	var changed []string
	for name, prev := range s {
		if now, ok := next[name]; !ok || now != prev {
			changed = append(changed, name)
		}
	}
	for name := range next {
		if _, ok := s[name]; !ok {
			changed = append(changed, name)
		}
	}
	for _, name := range hints {
		if f, ok := next[name]; ok && f.digest == "" {
			changed = append(changed, name)
		}
	}
	sort.Strings(changed)
	return uniqueStrings(changed)
}

func (b *Builder) startingDevServer() bool {
	return b.DevMode && !b.NativeTarget && !b.devWatching
}

// Keep the initial bundler's actual reads until the first rebuild. Attribute
// notifications can arrive after a generator has finished. Never discard a
// changed source based only on its timestamp or the event kind.
func (b *Builder) publishDevStartup() {
	if b.devContent != nil {
		b.devContent.published = true
	}
	c := b.diskCache
	if c == nil {
		return
	}
	c.mu.Lock()
	defer c.mu.Unlock()
	b.devStartupFiles = c.parsed
	c.parsed = nil
}

// Check the gap between the initial build and watch registration once.
// Only keep local source inputs the watcher would actually rebuild. Public
// assets and collection entries have their own reconciliation paths.
func (b *Builder) reconcileStartup(files map[string]string, outDir, publicDir string, ignores *gitIgnores) []string {
	var changed []string
	for path, digest := range files {
		if !trackedFile(path) || !isWithin(path, b.Root) || !managedPath(path, outDir) ||
			generatedDeclaration(path) || (internalName(path) && !layoutOrLoadingFile(path)) ||
			restartTrigger(b.Root, path) != "" || (publicDir != "" && isWithin(path, publicDir)) ||
			b.devContent.contains(path) || b.ignoredChange(ignores, path, false) {
			delete(files, path)
			continue
		}
		if digest == "" || devFileFingerprint(path).digest != digest {
			changed = append(changed, path)
		}
	}
	sort.Strings(changed)
	return changed
}
