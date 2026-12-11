package build

import (
	"bytes"
	"image"
	"image/color"
	"image/png"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func writeTestPNG(t *testing.T, path string, w, h int) {
	t.Helper()
	img := image.NewNRGBA(image.Rect(0, 0, w, h))
	for y := 0; y < h; y++ {
		for x := 0; x < w; x++ {
			img.Set(x, y, color.NRGBA{R: 200, G: 40, B: 90, A: 255})
		}
	}
	var buf bytes.Buffer
	if err := png.Encode(&buf, img); err != nil {
		t.Fatal(err)
	}
	if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(path, buf.Bytes(), 0o644); err != nil {
		t.Fatal(err)
	}
}

func TestWriteNativeIcon(t *testing.T) {
	root := t.TempDir()
	appDir := filepath.Join(t.TempDir(), "app")
	if err := os.MkdirAll(appDir, 0o755); err != nil {
		t.Fatal(err)
	}

	if rel, note, err := writeNativeIcon(root, "", appDir); rel != "" || note != "" || err != nil {
		t.Fatalf("no icon configured: got %q %q %v", rel, note, err)
	}

	// A non-square source is padded and scaled to the app.json size.
	writeTestPNG(t, filepath.Join(root, "assets", "icon.png"), 512, 300)
	rel, note, err := writeNativeIcon(root, "assets/icon.png", appDir)
	if err != nil || note != "" || rel != nativeIconFile {
		t.Fatalf("got %q %q %v", rel, note, err)
	}
	f, err := os.Open(filepath.Join(appDir, rel))
	if err != nil {
		t.Fatal(err)
	}
	cfg, err := png.DecodeConfig(f)
	f.Close()
	if err != nil {
		t.Fatal(err)
	}
	if cfg.Width != nativeIconSize || cfg.Height != nativeIconSize {
		t.Fatalf("icon is %dx%d, want %d", cfg.Width, cfg.Height, nativeIconSize)
	}

	// Outside the project: skipped with a note, nothing written.
	outside := filepath.Join(t.TempDir(), "other.png")
	writeTestPNG(t, outside, 64, 64)
	app2 := t.TempDir()
	for _, p := range []string{outside, "../" + filepath.Base(filepath.Dir(outside)) + "/other.png"} {
		rel, note, err = writeNativeIcon(root, p, app2)
		if err != nil || rel != "" || !strings.Contains(note, "outside the project") {
			t.Fatalf("%s: got %q %q %v", p, rel, note, err)
		}
	}
	if _, err := os.Stat(filepath.Join(app2, nativeIconFile)); !os.IsNotExist(err) {
		t.Fatalf("an icon outside the project was written: %v", err)
	}

	// Not an image: skipped with a note.
	if err := os.WriteFile(filepath.Join(root, "bad.png"), []byte("not a png"), 0o644); err != nil {
		t.Fatal(err)
	}
	rel, note, err = writeNativeIcon(root, "bad.png", app2)
	if err != nil || rel != "" || !strings.Contains(note, "native.icons") {
		t.Fatalf("bad image: got %q %q %v", rel, note, err)
	}
}
