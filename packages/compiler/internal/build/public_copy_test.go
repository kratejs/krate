package build

import (
	"fmt"
	"os"
	"path/filepath"
	"reflect"
	"strings"
	"testing"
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
	if _, err := os.Stat(filepath.Join(dst, "assets/.ignored")); !os.IsNotExist(err) {
		t.Fatalf("unexpected hidden output: %v", err)
	}
}
