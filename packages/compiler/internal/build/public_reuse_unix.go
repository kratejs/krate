//go:build !windows

package build

import (
	"bytes"
	"errors"
	"io"
	"os"
	"path/filepath"
	"sync/atomic"
	"syscall"
)

// Move an unchanged asset from private staging instead of writing a new
// sibling temp file. Neither timestamps nor the previous output are trusted.
// Generated files already at target retain the ordinary collision semantics.
func reusePublicAsset(old, target string, data []byte) bool {
	return matchesPublicAsset(old, data) && movePublicAsset(old, target)
}

func matchesPublicAsset(old string, data []byte) bool {
	info, err := os.Lstat(old)
	if err != nil || info.Mode() != 0644 || info.Size() != int64(len(data)) || !ownedByCurrentUser(info) {
		return false
	}
	st, ok := info.Sys().(*syscall.Stat_t)
	if !ok || st.Nlink != 1 {
		return false
	}
	f, err := os.Open(old)
	if err != nil {
		return false
	}
	defer f.Close()
	// Avoid keeping a second complete copy of a large asset in memory.
	buf := make([]byte, min(len(data), 64<<10))
	for len(data) > 0 {
		n := min(len(buf), len(data))
		if _, err := io.ReadFull(f, buf[:n]); err != nil || !bytes.Equal(buf[:n], data[:n]) {
			return false
		}
		data = data[n:]
	}
	return true
}

// A closed leaf with exactly the expected files can be published with a
// single rename. Fall back to per-file publication on any discrepancy.
func reusePublicDirectory(src, old, target string, before os.FileInfo) ([]string, bool) {
	if _, err := os.Lstat(target); !os.IsNotExist(err) {
		return nil, false
	}
	files, err := os.ReadDir(src)
	if err != nil || len(files) < 32 {
		return nil, false
	}
	prev, err := os.ReadDir(old)
	if err != nil || len(prev) != len(files) {
		return nil, false
	}
	names := make([]string, len(files))
	for i, d := range files {
		if !d.Type().IsRegular() || !prev[i].Type().IsRegular() || d.Name() != prev[i].Name() || isHiddenName(d.Name()) {
			return nil, false
		}
		names[i] = d.Name()
	}
	mismatch := errors.New("public directory changed")
	var changed atomic.Bool
	err = parallelLimit(len(files), 8, func(i int) error {
		if changed.Load() {
			return nil
		}
		info, err := files[i].Info()
		if err != nil || info.Size() > 1<<20 {
			changed.Store(true)
			return mismatch
		}
		data, err := os.ReadFile(filepath.Join(src, names[i]))
		if err != nil || !matchesPublicAsset(filepath.Join(old, names[i]), data) {
			changed.Store(true)
			return mismatch
		}
		return nil
	})
	if err != nil {
		return nil, false
	}
	// The private directory must still be the one we enumerated.
	after, err := os.Lstat(old)
	if err != nil || after.Mode() != os.ModeDir|0755 || !ownedByCurrentUser(after) ||
		!os.SameFile(before, after) || !before.ModTime().Equal(after.ModTime()) || !movePublicAsset(old, target) {
		return nil, false
	}
	return names, true
}
