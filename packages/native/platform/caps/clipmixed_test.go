package caps

import (
	"bytes"
	"encoding/binary"
	"image"
	"image/color"
	"image/png"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"unicode/utf16"
)

func testPNG(t *testing.T, w, h int) []byte {
	t.Helper()
	img := image.NewNRGBA(image.Rect(0, 0, w, h))
	img.SetNRGBA(0, 0, color.NRGBA{R: 10, G: 20, B: 30, A: 255})
	img.SetNRGBA(0, h-1, color.NRGBA{R: 200, G: 100, B: 50, A: 128})
	var b bytes.Buffer
	if err := png.Encode(&b, img); err != nil {
		t.Fatal(err)
	}
	return b.Bytes()
}

func TestValidatePNG(t *testing.T) {
	if err := ValidatePNG(testPNG(t, 3, 2)); err != nil {
		t.Fatal(err)
	}
	for name, b := range map[string][]byte{
		"empty":     nil,
		"text":      []byte("not a png"),
		"truncated": testPNG(t, 3, 2)[:20],
		"too big":   append(testPNG(t, 3, 2), make([]byte, MaxClipboardImage)...),
	} {
		if err := ValidatePNG(b); err == nil {
			t.Errorf("%s: accepted", name)
		}
	}
}

func TestValidateFiles(t *testing.T) {
	dir := t.TempDir()
	f := filepath.Join(dir, "a.txt")
	if err := os.WriteFile(f, []byte("x"), 0o600); err != nil {
		t.Fatal(err)
	}
	if err := ValidateFiles([]string{f, dir}); err != nil {
		t.Fatal(err)
	}
	for _, bad := range []string{"", "rel/a.txt", filepath.Join(dir, "missing"), f + "\x00"} {
		if err := ValidateFiles([]string{f, bad}); err == nil {
			t.Errorf("accepted %q", bad)
		}
	}
	d := ClipboardData{Text: "t", Image: []byte("nope")}
	if d.Validate() == nil {
		t.Error("bad image accepted by Validate")
	}
}

func TestAppliedAndEmpty(t *testing.T) {
	if !(ClipboardData{}).Empty() {
		t.Fatal("zero value not empty")
	}
	d := ClipboardData{Text: "a", Image: []byte{1}, Files: []string{"/x"}}
	if d.Empty() {
		t.Fatal("empty")
	}
	if got := strings.Join(d.Applied(), ","); got != "text,image,files" {
		t.Fatalf("applied %q", got)
	}
}

func TestURILists(t *testing.T) {
	paths := []string{"/tmp/a b.png", "/tmp/\u00e9.txt"}
	if got, want := URIList(paths), "file:///tmp/a%20b.png\r\nfile:///tmp/%C3%A9.txt\r\n"; got != want {
		t.Fatalf("uri-list %q", got)
	}
	if got, want := GnomeCopiedFiles(paths), "copy\nfile:///tmp/a%20b.png\nfile:///tmp/%C3%A9.txt"; got != want {
		t.Fatalf("gnome %q", got)
	}
}

func TestEncodeDropFiles(t *testing.T) {
	b := EncodeDropFiles([]string{`C:\a.txt`, `D:\\\u00e9`})
	if binary.LittleEndian.Uint32(b[0:]) != 20 || binary.LittleEndian.Uint32(b[16:]) != 1 {
		t.Fatalf("header %v", b[:20])
	}
	body := b[20:]
	if len(body)%2 != 0 {
		t.Fatal("odd body")
	}
	u := make([]uint16, len(body)/2)
	for i := range u {
		u[i] = binary.LittleEndian.Uint16(body[i*2:])
	}
	if n := len(u); u[n-1] != 0 || u[n-2] != 0 {
		t.Fatal("no double NUL")
	}
	parts := strings.Split(string(utf16.Decode(u[:len(u)-1])), "\x00")
	if len(parts) != 3 || parts[0] != `C:\a.txt` || parts[1] != `D:\\\u00e9` || parts[2] != "" {
		t.Fatalf("paths %q", parts)
	}
	if binary.LittleEndian.Uint32(DropEffectCopy()) != 1 {
		t.Fatal("drop effect")
	}
}

func TestEncodeDIBV5(t *testing.T) {
	b, err := EncodeDIBV5(testPNG(t, 3, 2))
	if err != nil {
		t.Fatal(err)
	}
	le := binary.LittleEndian
	if len(b) != 124+3*2*4 || le.Uint32(b[0:]) != 124 || le.Uint32(b[4:]) != 3 || le.Uint32(b[8:]) != 2 {
		t.Fatalf("header len %d", len(b))
	}
	if le.Uint16(b[14:]) != 32 || le.Uint32(b[16:]) != 3 || le.Uint32(b[52:]) != 0xFF000000 {
		t.Fatal("bad format fields")
	}
	px := b[124:]
	// Bottom-up: the first stored row is image row 1 (the last), BGRA.
	if got := px[:4]; !bytes.Equal(got, []byte{50, 100, 200, 128}) {
		t.Fatalf("first stored pixel %v", got)
	}
	if got := px[3*4 : 3*4+4]; !bytes.Equal(got, []byte{30, 20, 10, 255}) {
		t.Fatalf("top-left pixel %v", got)
	}
	if _, err := EncodeDIBV5([]byte("x")); err == nil {
		t.Fatal("bad png accepted")
	}
}

func TestCFHTMLEnvelope(t *testing.T) {
	b := EncodeCFHTML("<b>hi</b>", "")
	if !bytes.HasPrefix(b, []byte("Version:0.9\r\nStartHTML:")) {
		t.Fatalf("header %q", b[:30])
	}
	if got := DecodeCFHTML(append(b, 0)); got != "<b>hi</b>" {
		t.Fatalf("round trip %q", got)
	}
	fields := map[string]int{}
	for _, l := range strings.Split(string(b[:strings.Index(string(b), "<html>")]), "\r\n") {
		if k, v, ok := strings.Cut(l, ":"); ok {
			n := 0
			for _, c := range v {
				n = n*10 + int(c-'0')
			}
			fields[k] = n
		}
	}
	if fields["EndHTML"] != len(b) || string(b[fields["StartFragment"]:fields["EndFragment"]]) != "<b>hi</b>" {
		t.Fatalf("offsets %v len %d", fields, len(b))
	}
}
