package build

import (
	"errors"
	"io/fs"
	"os"
	"path/filepath"
	"slices"
	"testing"
)

func TestWalkOutputFiles(t *testing.T) {
	root := t.TempDir()
	for _, rel := range []string{"a.txt", "a/leaf", "a/nested/leaf", "b/leaf", "b/children/nested/page.html", "b/node_modules/foo", "node_modules/a", "index.html", "b/.krate/foo", "c/.krate", "c/leaf"} {
		path := filepath.Join(root, rel)
		if err := os.MkdirAll(filepath.Dir(path), 0755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(path, nil, 0644); err != nil {
			t.Fatal(err)
		}
	}
	if err := os.Symlink(filepath.Join(root, "a"), filepath.Join(root, "alias")); err != nil {
		t.Logf("symlink unavailable: %v", err)
	}
	var got, want []string
	skip := []string{"node_modules", ".krate"}
	if err := filepath.WalkDir(root, func(path string, d fs.DirEntry, err error) error {
		if err != nil {
			return err
		}
		if d.IsDir() {
			if slices.Contains(skip, d.Name()) {
				return filepath.SkipDir
			}
			return nil
		}
		want = append(want, path)
		return nil
	}); err != nil {
		t.Fatal(err)
	}
	if err := walkOutputFiles(root, func(path string, d fs.DirEntry) error {
		got = append(got, path)
		if d.Name() != filepath.Base(path) || d.IsDir() {
			t.Errorf("unexpected entry %v at %s", d, path)
		}
		return nil
	}, skip...); err != nil {
		t.Fatal(err)
	}
	if !slices.Equal(got, want) {
		t.Errorf("walk order %q, want %q", got, want)
	}
	stop := errors.New("stop")
	if err := walkOutputFiles(root, func(string, fs.DirEntry) error { return stop }); err != stop {
		t.Errorf("visitor error = %v", err)
	}
	if err := walkOutputFiles(filepath.Join(root, "missing"), nil); !errors.Is(err, fs.ErrNotExist) {
		t.Errorf("missing root error = %v", err)
	}
}
