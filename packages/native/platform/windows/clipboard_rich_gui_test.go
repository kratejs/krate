//go:build windows

package windows

import (
	"bytes"
	"encoding/binary"
	"image"
	"image/png"
	"os"
	"path/filepath"
	"testing"

	"github.com/kratejs/krate/packages/native/platform/caps"
)

func TestGUIClipboardRich(t *testing.T) {
	needGUI(t)
	a := guiApp
	d := caps.ClipboardData{Text: "héllo plain", HTML: "<p>héllo <b>rich</b></p>", RTF: "{\\rtf1\\ansi hello}"}
	if err := a.WriteRich(d); err != nil {
		t.Fatal(err)
	}
	if s, err := a.ReadText(); err != nil || s != d.Text {
		t.Fatalf("text %q %v", s, err)
	}
	if h, err := a.ReadHTML(); err != nil || h != d.HTML {
		t.Fatalf("html %q %v", h, err)
	}
	if r, err := a.ReadRTF(); err != nil || r != d.RTF {
		t.Fatalf("rtf %q %v", r, err)
	}
	// The raw entry is the CF_HTML envelope.
	raw, err := a.ReadFormat("HTML Format")
	if err != nil || !bytes.HasPrefix(raw, []byte("Version:0.9\r\n")) {
		t.Fatalf("raw HTML Format %q %v", raw, err)
	}
	fm, err := a.ClipboardFormats()
	if err != nil {
		t.Fatal(err)
	}
	has := map[string]bool{}
	for _, f := range fm {
		has[f] = true
	}
	if !has["text/plain"] || !has["text/html"] || !has["text/rtf"] {
		t.Fatalf("formats %v", fm)
	}
	payload := []byte{0, 1, 2, 250, 'x'}
	if err := a.WriteFormat("application/x-krate-test", payload); err != nil {
		t.Fatal(err)
	}
	if b, err := a.ReadFormat("application/x-krate-test"); err != nil || !bytes.Equal(b, payload) {
		t.Fatalf("custom %v %v", b, err)
	}
	if h, _ := a.ReadHTML(); h != "" {
		t.Fatalf("html survived a replacing write: %q", h)
	}
	if err := a.WriteFormat("text/html", []byte("<i>only</i>")); err != nil {
		t.Fatal(err)
	}
	if h, _ := a.ReadHTML(); h != "<i>only</i>" {
		t.Fatalf("html %q", h)
	}
	if err := a.Clear(); err != nil {
		t.Fatal(err)
	}
}

func TestGUIClipboardMixed(t *testing.T) {
	needGUI(t)
	a := guiApp
	dir := t.TempDir()
	f1, f2 := filepath.Join(dir, "one.txt"), filepath.Join(dir, "two words.png")
	for _, f := range []string{f1, f2} {
		if err := os.WriteFile(f, []byte("x"), 0o600); err != nil {
			t.Fatal(err)
		}
	}
	var pngBuf bytes.Buffer
	if err := png.Encode(&pngBuf, image.NewNRGBA(image.Rect(0, 0, 4, 3))); err != nil {
		t.Fatal(err)
	}
	d := caps.ClipboardData{
		Text:  "prompt h\u00e9llo",
		HTML:  "<p>prompt <b>html</b></p>",
		RTF:   "{\\rtf1\\ansi hello}",
		Image: pngBuf.Bytes(),
		Files: []string{f1, f2},
	}
	if err := a.WriteRich(d); err != nil {
		t.Fatal(err)
	}
	fm, err := a.ClipboardFormats()
	if err != nil {
		t.Fatal(err)
	}
	has := map[string]bool{}
	for _, f := range fm {
		has[f] = true
	}
	for _, want := range []string{"text/plain", "text/html", "text/rtf", "image/png", "text/uri-list", "Preferred DropEffect"} {
		if !has[want] {
			t.Errorf("formats %v lack %s", fm, want)
		}
	}
	if s, err := a.ReadText(); err != nil || s != d.Text {
		t.Fatalf("text %q %v", s, err)
	}
	if h, err := a.ReadHTML(); err != nil || h != d.HTML {
		t.Fatalf("html %q %v", h, err)
	}
	if img, err := a.ReadImage(); err != nil || !bytes.Equal(img, d.Image) {
		t.Fatalf("image %d bytes %v", len(img), err)
	}
	files, err := a.ReadFiles()
	if err != nil || len(files) != 2 || files[0] != f1 || files[1] != f2 {
		t.Fatalf("files %v %v", files, err)
	}
	if b, _ := a.ReadFormat("Preferred DropEffect"); len(b) != 4 || binary.LittleEndian.Uint32(b) != 1 {
		t.Fatalf("drop effect %v", b)
	}
	if err := a.Clear(); err != nil {
		t.Fatal(err)
	}
}
