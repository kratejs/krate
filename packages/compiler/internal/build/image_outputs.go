package build

import (
	"fmt"
	"os"
	"path/filepath"
	"strings"

	"github.com/kratejs/krate/packages/compiler/internal/bundler"
	"github.com/kratejs/krate/packages/compiler/internal/fsutil"
)

// Include layout images in each consuming page's replay dependencies.
func (b *Builder) layoutImageDeps(deps []string, bundle *bundler.Bundle) []string {
	for _, mod := range bundle.Modules {
		if mod == nil {
			continue
		}
		if v, ok := b.progImageInputs.Load(mod.Program); ok {
			deps = append(deps, v.(imageInputs).paths...)
		}
	}
	return deps
}

// Cold transforms, already-lowered programs and disk replay all contribute
// to one set. Never publish the contents of an entire persistent cache.
func (b *Builder) registerImageOutputs(paths []string) {
	for _, p := range paths {
		if strings.Contains(p, ".krate") && filepath.Dir(p) == filepath.Join(b.Root, ".krate", "cache", "images") {
			b.imageOutputs.Store(p, true)
		}
	}
}

func (b *Builder) copyImageCacheToOut() error {
	var err error
	b.imageOutputs.Range(func(k, v any) bool {
		path := k.(string)
		info, e := os.Lstat(path)
		if e != nil {
			err = e
			return false
		}
		if !info.Mode().IsRegular() {
			err = fmt.Errorf("invalid image variant %s", path)
			return false
		}
		data, e := os.ReadFile(path)
		if e != nil {
			err = e
			return false
		}
		err = fsutil.WriteFileAtomic(filepath.Join(b.Cfg.OutDir, "_krate", "images", filepath.Base(path)), data, 0644)
		return err == nil
	})
	return err
}
