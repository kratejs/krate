package caps

import (
	"bytes"
	"encoding/binary"
	"errors"
	"fmt"
	"image"
	"image/draw"
	"image/png"
	"net/url"
	"os"
	"path/filepath"
	"strings"
	"unicode/utf16"
)

// Limits for one mixed clipboard write.
const (
	// MaxClipboardImage is the largest PNG, in bytes, a write accepts.
	MaxClipboardImage = 32 << 20
	// MaxClipboardPixels bounds the decoded size of the image, because
	// Windows also gets an uncompressed bitmap of it.
	MaxClipboardPixels = 50 << 20
	// MaxClipboardFiles is the most files one write accepts.
	MaxClipboardFiles = 4096
)

// ValidatePNG checks that b is a PNG within the clipboard limits.
func ValidatePNG(b []byte) error {
	if len(b) == 0 {
		return errors.New("clipboard: the image is empty")
	}
	if len(b) > MaxClipboardImage {
		return fmt.Errorf("clipboard: the image is larger than %d bytes", MaxClipboardImage)
	}
	if !bytes.HasPrefix(b, []byte("\x89PNG\r\n\x1a\n")) {
		return errors.New("clipboard: the image is not a valid PNG")
	}
	cfg, err := png.DecodeConfig(bytes.NewReader(b))
	if err != nil {
		return errors.New("clipboard: the image is not a valid PNG: " + err.Error())
	}
	if cfg.Width <= 0 || cfg.Height <= 0 || cfg.Width*cfg.Height > MaxClipboardPixels {
		return fmt.Errorf("clipboard: the image is %dx%d, over the %d pixel limit", cfg.Width, cfg.Height, MaxClipboardPixels)
	}
	return nil
}

// ValidateFiles checks that every path is absolute and names an existing
// file or directory.
func ValidateFiles(paths []string) error {
	if len(paths) > MaxClipboardFiles {
		return fmt.Errorf("clipboard: more than %d files", MaxClipboardFiles)
	}
	for _, p := range paths {
		switch {
		case p == "" || strings.ContainsRune(p, 0):
			return errors.New("clipboard: empty or invalid file path")
		case !filepath.IsAbs(p):
			return fmt.Errorf("clipboard: file path %q is not absolute", p)
		}
		if _, err := os.Stat(p); err != nil {
			return fmt.Errorf("clipboard: file %q does not exist or cannot be read", p)
		}
	}
	return nil
}

// Validate checks the image and files of d. The text fields need no check.
func (d ClipboardData) Validate() error {
	if len(d.Image) > 0 {
		if err := ValidatePNG(d.Image); err != nil {
			return err
		}
	}
	return ValidateFiles(d.Files)
}

func fileURIs(paths []string) []string {
	uris := make([]string, 0, len(paths))
	for _, f := range paths {
		uris = append(uris, (&url.URL{Scheme: "file", Path: filepath.ToSlash(f)}).String())
	}
	return uris
}

// URIList returns paths as a text/uri-list body (CRLF terminated lines).
func URIList(paths []string) string {
	return strings.Join(fileURIs(paths), "\r\n") + "\r\n"
}

// GnomeCopiedFiles returns paths as an x-special/gnome-copied-files body:
// the action "copy", then one URI per line.
func GnomeCopiedFiles(paths []string) string {
	return "copy\n" + strings.Join(fileURIs(paths), "\n")
}

// EncodeDropFiles returns a CF_HDROP payload: a DROPFILES header followed by
// a double-NUL terminated list of UTF-16 paths.
func EncodeDropFiles(paths []string) []byte {
	// DROPFILES { DWORD pFiles; POINT pt; BOOL fNC; BOOL fWide; } is 20 bytes.
	b := make([]byte, 20)
	binary.LittleEndian.PutUint32(b[0:], 20)
	binary.LittleEndian.PutUint32(b[16:], 1)
	var u []uint16
	for _, p := range paths {
		u = append(u, utf16.Encode([]rune(p))...)
		u = append(u, 0)
	}
	u = append(u, 0)
	for _, c := range u {
		b = binary.LittleEndian.AppendUint16(b, c)
	}
	return b
}

// DropEffectCopy is the "Preferred DropEffect" payload for a copy.
func DropEffectCopy() []byte { return binary.LittleEndian.AppendUint32(nil, 1) }

// EncodeDIBV5 converts PNG data to a CF_DIBV5 payload: a BITMAPV5HEADER and
// bottom-up 32-bit BGRA pixels with straight alpha.
func EncodeDIBV5(pngData []byte) ([]byte, error) {
	if err := ValidatePNG(pngData); err != nil {
		return nil, err
	}
	img, err := png.Decode(bytes.NewReader(pngData))
	if err != nil {
		return nil, errors.New("clipboard: the image is not a valid PNG: " + err.Error())
	}
	r := img.Bounds()
	w, h := r.Dx(), r.Dy()
	src := image.NewNRGBA(image.Rect(0, 0, w, h))
	draw.Draw(src, src.Bounds(), img, r.Min, draw.Src)
	const hdr = 124
	b := make([]byte, hdr, hdr+w*h*4)
	le := binary.LittleEndian
	le.PutUint32(b[0:], hdr)
	le.PutUint32(b[4:], uint32(w))
	le.PutUint32(b[8:], uint32(h))
	le.PutUint16(b[12:], 1)
	le.PutUint16(b[14:], 32)
	le.PutUint32(b[16:], 3) // BI_BITFIELDS
	le.PutUint32(b[20:], uint32(w*h*4))
	le.PutUint32(b[40:], 0x00FF0000) // red mask
	le.PutUint32(b[44:], 0x0000FF00) // green mask
	le.PutUint32(b[48:], 0x000000FF) // blue mask
	le.PutUint32(b[52:], 0xFF000000) // alpha mask
	le.PutUint32(b[56:], 0x73524742) // LCS_sRGB
	le.PutUint32(b[108:], 4)         // LCS_GM_IMAGES
	for y := h - 1; y >= 0; y-- {
		row := src.Pix[y*src.Stride : y*src.Stride+w*4]
		for x := 0; x < w; x++ {
			b = append(b, row[x*4+2], row[x*4+1], row[x*4], row[x*4+3])
		}
	}
	return b, nil
}
