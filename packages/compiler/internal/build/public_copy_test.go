package build

import (
	"fmt"
	"os"
	"path/filepath"
	"reflect"
	"strings"
	"testing"
	"time"
)

func TestPublicCopyOrderAndContents(t *testing.T) {
	src, dst := t.TempDir(), t.TempDir()
	var want []string
	// Exercise a full batch, a large serial copy and a final partial batch.
	for i := 0; i < 258; i++ {
		name := fmt.Sprintf("assets/%04d.txt", i)
		want = append(want, name)
		writeFileRel(t, src, name, name)
	}
	writeFileRel(t, src, "assets/.ignored", "hidden")
	large := strings.Repeat("x", 1<<20+1)
	writeFileRel(t, src, "assets/0256.txt", large)
	got, err := copyDirToOut(src, dst)
	if err != nil || !reflect.DeepEqual(got, want) {
		t.Fatalf("manifest order or content mismatch (%d files): %v", len(got), err)
	}
	for i, name := range want {
		expected := name
		if i == 256 {
			expected = large
		}
		data, err := os.ReadFile(filepath.Join(dst, name))
		if err != nil || string(data) != expected {
			t.Fatalf("bad copy of %s: %v", name, err)
		}
	}
	next := t.TempDir()
	if err := os.WriteFile(filepath.Join(src, "assets/0256.txt"), []byte(large[:len(large)-1]+"y"), 0644); err != nil {
		t.Fatal(err)
	}
	if _, err := copyPublicDir(src, next, dst); err != nil {
		t.Fatal(err)
	}
	if b, err := os.ReadFile(filepath.Join(next, "assets/0256.txt")); err != nil || string(b) != large[:len(large)-1]+"y" {
		t.Fatal("large public asset lost tail update")
	}
	if _, err := os.Stat(filepath.Join(dst, "assets/.ignored")); !os.IsNotExist(err) {
		t.Fatalf("unexpected hidden output: %v", err)
	}
}

func TestPublicCopyReusesOnlyMatchingFiles(t *testing.T) {
	src, prev, dst := t.TempDir(), t.TempDir(), t.TempDir()
	for _, file := range []string{"changed.txt", "corrupt.txt", "missing.txt", "nested/same.txt", "generated.txt"} {
		writeFileRel(t, src, file, "live")
		if file != "missing.txt" {
			writeFileRel(t, prev, file, "live")
		}
	}
	writeFileRel(t, prev, "gone.txt", "deleted")
	writeFileRel(t, prev, "changed.txt", "past")
	writeFileRel(t, prev, "corrupt.txt", "oops")
	writeFileRel(t, dst, "generated.txt", "generated")
	for _, dir := range []string{src, prev} {
		path := filepath.Join(dir, "changed.txt")
		stamp := time.Unix(100000, 0)
		if err := os.Chtimes(path, stamp, stamp); err != nil {
			t.Fatal(err)
		}
	}
	unchanged := filepath.Join(prev, "nested/same.txt")
	if err := os.Chmod(unchanged, 0644); err != nil {
		t.Fatal(err)
	}
	old, err := os.Stat(unchanged)
	if err != nil {
		t.Fatal(err)
	}
	got, err := copyPublicDir(src, dst, prev)
	if err != nil {
		t.Fatal(err)
	}
	want := []string{"changed.txt", "corrupt.txt", "generated.txt", "missing.txt", "nested/same.txt"}
	if !reflect.DeepEqual(got, want) {
		t.Fatalf("manifest %v", got)
	}
	for _, file := range got {
		if data, err := os.ReadFile(filepath.Join(dst, file)); err != nil || string(data) != "live" {
			t.Fatalf("%s got %q, %v", file, data, err)
		}
	}
	if _, err := os.Stat(filepath.Join(dst, "gone.txt")); !os.IsNotExist(err) {
		t.Fatalf("deleted asset published: %v", err)
	}
	fresh, err := os.Stat(filepath.Join(dst, "nested/same.txt"))
	if err != nil {
		t.Fatal(err)
	}
	if hasUnixPerms && !os.SameFile(old, fresh) {
		t.Fatal("matching file was rewritten")
	}
}

func TestPublicCopyNeverAdoptsStagedLinks(t *testing.T) {
	if !hasUnixPerms {
		t.Skip("requires Unix links")
	}
	src, prev, dst, external := t.TempDir(), t.TempDir(), t.TempDir(), t.TempDir()
	for _, file := range []string{"child/asset", "hard", "soft"} {
		writeFileRel(t, src, file, "live")
	}
	writeFileRel(t, external, "asset", "live")
	file := filepath.Join(external, "asset")
	writeFileRel(t, external, "independent", "live")
	if err := os.Symlink(external, filepath.Join(prev, "child")); err != nil {
		t.Fatal(err)
	}
	if err := os.Symlink(file, filepath.Join(prev, "soft")); err != nil {
		t.Fatal(err)
	}
	if err := os.Link(filepath.Join(external, "independent"), filepath.Join(prev, "hard")); err != nil {
		t.Fatal(err)
	}
	got, err := copyPublicDir(src, dst, prev)
	if err != nil || len(got) != 3 {
		t.Fatalf("copied %v: %v", got, err)
	}
	if _, err := os.Stat(file); err != nil {
		t.Fatal(err)
	}
	writeFileRel(t, external, "independent", "mutated")
	for _, name := range got {
		target := filepath.Join(dst, name)
		if info, err := os.Lstat(target); err != nil || !info.Mode().IsRegular() {
			t.Fatalf("expected regular file %s, %v", name, err)
		}
		if b, err := os.ReadFile(target); err != nil || string(b) != "live" {
			t.Fatalf("unexpected content %s, %v", b, err)
		}
	}
}

func TestPublicCopyWholeDirectory(t *testing.T) {
	if !hasUnixPerms {
		t.Skip("requires Unix staging")
	}
	for _, test := range []string{"unchanged", "corrupt", "deleted", "generated", "link", "mode"} {
		t.Run(test, func(t *testing.T) {
			src, prev, dst := t.TempDir(), t.TempDir(), t.TempDir()
			writeFileRel(t, src, "a", "first")
			want := []string{"a"}
			for i := 0; i < 40; i++ {
				rel := fmt.Sprintf("img/%02d", i)
				want = append(want, rel)
				writeFileRel(t, src, rel, "live")
				writeFileRel(t, prev, rel, "live")
				if err := os.Chmod(filepath.Join(prev, rel), 0644); err != nil {
					t.Fatal(err)
				}
			}
			old := filepath.Join(prev, "img")
			if err := os.Chmod(old, 0755); err != nil {
				t.Fatal(err)
			}
			info, err := os.Stat(old)
			if err != nil {
				t.Fatal(err)
			}
			switch test {
			case "mode":
				if err := os.Chmod(old, 0777); err != nil {
					t.Fatal(err)
				}
			case "corrupt":
				writeFileRel(t, old, "22", "oops")
			case "deleted":
				writeFileRel(t, old, "deleted", "gone")
			case "generated":
				writeFileRel(t, dst, "img/other", "generated")
			case "link":
				if err := os.Remove(filepath.Join(old, "22")); err != nil {
					t.Fatal(err)
				}
				if err := os.Symlink(filepath.Join(src, "img/22"), filepath.Join(old, "22")); err != nil {
					t.Fatal(err)
				}
			}
			got, err := copyPublicDir(src, dst, prev)
			if err != nil || !reflect.DeepEqual(got, want) {
				t.Fatalf("manifest %v: %v", got, err)
			}
			next, err := os.Stat(filepath.Join(dst, "img"))
			if err != nil {
				t.Fatal(err)
			}
			if os.SameFile(info, next) != (test == "unchanged") {
				t.Fatalf("incorrect directory reuse")
			}
			if _, err := os.Stat(filepath.Join(dst, "img/deleted")); !os.IsNotExist(err) {
				t.Fatal("stale asset")
			}
			if test == "generated" && readOut(t, dst, "img/other") != "generated" {
				t.Fatal("lost generated file")
			}
			for _, rel := range got[1:] {
				if info, err := os.Lstat(filepath.Join(dst, rel)); err != nil || !info.Mode().IsRegular() || readOut(t, dst, rel) != "live" {
					t.Fatalf("bad output %s", rel)
				}
			}
		})
	}
}
