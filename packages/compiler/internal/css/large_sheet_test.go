package css

import (
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestDeepStylesheetCascade(t *testing.T) {
	dir := t.TempDir()
	for i := 0; i <= maxImportDepth; i++ {
		text := fmt.Sprintf(".s%d{}", i)
		if i > 0 {
			text = fmt.Sprintf("@charset \"UTF-8\";\n@import \"s%d.css\";\n", i-1) + text
		}
		if err := os.WriteFile(filepath.Join(dir, fmt.Sprintf("s%d.css", i)), []byte(text), 0644); err != nil {
			t.Fatal(err)
		}
	}
	reads := 0
	var missing []MissingImport
	opts := ImportOptions{OnRead: func(string) { reads++ }, Missing: func(m MissingImport) { missing = append(missing, m) }}
	got := InlineImportsWith(`@import "s79.css" layer(shared);.last{}`, dir, opts)
	var want strings.Builder
	want.WriteString("@layer shared{")
	for i := 0; i < 80; i++ {
		fmt.Fprintf(&want, ".s%d{}", i)
	}
	want.WriteString("}.last{}")
	if reads != 80 || len(missing) != 0 || strings.ReplaceAll(got, "\n", "") != want.String() {
		t.Fatalf("read %d files, errors %v, got %s", reads, missing, got)
	}
	InlineImportsWith(fmt.Sprintf("@import \"s%d.css\";", maxImportDepth), dir, opts)
	if len(missing) != 1 || filepath.Base(missing[0].From) != "s1.css" || missing[0].Line != 2 || missing[0].Target != "s0.css" {
		t.Fatalf("import limit should identify the blocked file, got %+v", missing)
	}
}

func TestRestoreCSSMarkers(t *testing.T) {
	var p cssLiteralProtector
	for i := 0; i < 1200; i++ {
		p.add(fmt.Sprintf("'keep %d  spaces'", i))
	}
	s := p.token(1199) + p.token(20) + "URL" + p.token(20) + p.token(0)
	if got := p.restore(s); got != "'keep 1199  spaces''keep 20  spaces'URL'keep 20  spaces''keep 0  spaces'" {
		t.Fatalf("bad marker order: %q", got)
	}
}
