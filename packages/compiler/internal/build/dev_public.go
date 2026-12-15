package build

import (
	"bytes"
	"crypto/rand"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
)

// syncPublic starts the batch on the first actual difference. Compare the
// served copy, not just source metadata: same-size edits and damaged or
// deleted output must still be published.
func (b *Builder) syncPublic(publicDir string, paths []string, begin func()) bool {
	if publicDir == "" {
		return false
	}
	out := b.Cfg.OutDir
	if !filepath.IsAbs(out) {
		out = filepath.Join(b.Root, out)
	}
	src, err := os.OpenRoot(publicDir)
	if err != nil {
		return false
	}
	defer src.Close()
	if err := os.MkdirAll(out, 0755); err != nil {
		return false
	}
	dst, err := os.OpenRoot(out)
	if err != nil {
		return false
	}
	defer dst.Close()
	started, applied := false, false
	for _, p := range paths {
		rel, err := filepath.Rel(publicDir, p)
		if err != nil || rel == "." || !filepath.IsLocal(rel) || isHiddenPath(rel) {
			continue
		}
		info, srcErr := src.Stat(rel)
		prev, dstErr := dst.Lstat(rel)
		if dstErr != nil && !errors.Is(dstErr, os.ErrNotExist) {
			continue
		}
		switch {
		case errors.Is(srcErr, os.ErrNotExist):
			if prev == nil {
				continue
			}
		case srcErr != nil:
			// An unreadable source is not a deletion.
			continue
		case info.IsDir():
			if prev != nil && prev.IsDir() {
				continue
			}
		case !info.Mode().IsRegular():
			continue
		case prev != nil && prev.Mode() == info.Mode() && prev.Size() == info.Size() && samePublicBytes(src, dst, rel):
			continue
		}
		if !started {
			started = true
			begin()
			defer b.devTimer.time("public")()
		}
		switch {
		case info == nil:
			err = dst.RemoveAll(rel)
		case info.IsDir():
			err = dst.MkdirAll(rel, 0755)
		default:
			err = copyPublicFile(src, dst, rel, info.Mode().Perm())
		}
		if err != nil {
			fmt.Fprintf(b.stderr(), "  %sWarning: syncing public/%s:%s %v\n", cYellow, filepath.ToSlash(rel), cReset, err)
			continue
		}
		applied = true
		printf("  %s*%s public/%s synced\n", cCyan, cReset, filepath.ToSlash(rel))
	}
	return applied
}

func samePublicBytes(src, dst *os.Root, rel string) bool {
	a, err := src.Open(rel)
	if err != nil {
		return false
	}
	defer a.Close()
	b, err := dst.Open(rel)
	if err != nil {
		return false
	}
	defer b.Close()
	var x, y [32 << 10]byte
	for {
		n, e1 := io.ReadFull(a, x[:])
		m, e2 := io.ReadFull(b, y[:])
		if e1 != e2 || n != m || !bytes.Equal(x[:n], y[:m]) {
			return false
		}
		if e1 != nil {
			return e1 == io.EOF || e1 == io.ErrUnexpectedEOF
		}
	}
}

// Publish by rename so a symlink in place of the asset is replaced, never
// written through, and the dev server cannot read a partly copied file.
func copyPublicFile(src, dst *os.Root, rel string, mode os.FileMode) error {
	in, err := src.Open(rel)
	if err != nil {
		return err
	}
	defer in.Close()
	dir := filepath.Dir(rel)
	if err := dst.MkdirAll(dir, 0755); err != nil {
		return err
	}
	tmp := filepath.Join(dir, ".krate-"+rand.Text())
	f, err := dst.OpenFile(tmp, os.O_CREATE|os.O_EXCL|os.O_WRONLY, 0600)
	if err != nil {
		return err
	}
	_, err = io.Copy(f, in)
	if err == nil {
		err = f.Chmod(mode)
	}
	if closeErr := f.Close(); err == nil {
		err = closeErr
	}
	if err == nil {
		err = dst.Rename(tmp, rel)
	}
	if err != nil {
		_ = dst.Remove(tmp)
	}
	return err
}
