package imageproc

import (
	"image"
	"image/color"
	"math/rand"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

// uiImage draws what a screenshot of an interface looks like to an encoder:
// large flat panels, hairline borders and rows of small text-like strokes in a
// handful of colours.
func uiImage(w, h int) image.Image {
	img := image.NewRGBA(image.Rect(0, 0, w, h))
	fill := func(x0, y0, x1, y1 int, c color.RGBA) {
		for y := y0; y < y1 && y < h; y++ {
			for x := x0; x < x1 && x < w; x++ {
				img.SetRGBA(x, y, c)
			}
		}
	}
	fill(0, 0, w, h, color.RGBA{250, 250, 250, 255})
	fill(0, 0, w, h/8, color.RGBA{30, 90, 220, 255})
	fill(0, h/8, w/5, h, color.RGBA{238, 240, 244, 255})
	ink := []color.RGBA{{20, 20, 20, 255}, {90, 90, 100, 255}, {30, 90, 220, 255}, {200, 40, 40, 255}}
	for row := 0; row < 40; row++ {
		y := h/8 + 20 + row*(h/48)
		for col := 0; col < 30; col++ {
			x := w/5 + 24 + col*(w/40)
			stroke := ink[(row*7+col*3)%len(ink)]
			fill(x, y, x+3+(row*col)%9, y+2, stroke)
			fill(x, y+5, x+2+(row+col)%7, y+6, stroke)
		}
		fill(w/5+20, y-4, w-20, y-3, color.RGBA{220, 222, 228, 255})
	}
	return img
}

// photoImage is a smooth scene with sensor-like noise, the kind of picture
// that lossy WebP encodes far smaller than PNG.
func photoImage(w, h int) image.Image {
	rng := rand.New(rand.NewSource(7))
	img := image.NewRGBA(image.Rect(0, 0, w, h))
	for y := 0; y < h; y++ {
		for x := 0; x < w; x++ {
			n := rng.Intn(24) - 12
			clamp := func(v int) uint8 {
				if v < 0 {
					return 0
				}
				if v > 255 {
					return 255
				}
				return uint8(v)
			}
			img.SetRGBA(x, y, color.RGBA{clamp(x*255/w + n), clamp(y*255/h + n), clamp(120 + (x+y)*60/(w+h) + n), 255})
		}
	}
	return img
}

// A WebP variant larger than the fallback of the same width costs a visitor
// more than the plain file, and a browser takes the first <source> it can
// decode: the WebP set is left out when it is not smaller at every width.
func TestWebPLargerThanTheFallbackIsLeftOut(t *testing.T) {
	root := t.TempDir()
	src := filepath.Join(root, "public", "screen.png")
	_ = os.MkdirAll(filepath.Dir(src), 0755)
	writeTestPNG(t, src, uiImage(1200, 900))

	res, err := ProcessImage(root, src, 600, 450, 82, false)
	if err != nil {
		t.Fatal(err)
	}
	if len(res.Fallback) == 0 {
		t.Fatal("the fallback set is missing")
	}
	cache := filepath.Join(root, ".krate", "cache", "images")
	var fbSize, webpSize int64
	for _, e := range res.Fallback {
		fi, err := os.Stat(filepath.Join(cache, filepath.Base(e.FilePath)))
		if err != nil {
			t.Fatal(err)
		}
		fbSize += fi.Size()
	}
	entries, _ := os.ReadDir(cache)
	for _, e := range entries {
		if strings.HasSuffix(e.Name(), ".webp") {
			fi, _ := e.Info()
			webpSize += fi.Size()
		}
	}
	t.Logf("fallback %d bytes, webp on disk %d bytes, webp entries %d", fbSize, webpSize, len(res.WebP))
	if len(res.WebP) != 0 {
		t.Errorf("a WebP set that is larger than the fallback was kept: %+v", res.WebP)
	}
	if webpSize != 0 {
		t.Errorf("the dropped WebP files stay in the cache directory that ships (%d bytes)", webpSize)
	}
	// A rebuild answers from the cache with the same set and no stray files.
	again, err := ProcessImage(root, src, 600, 450, 82, false)
	if err != nil {
		t.Fatal(err)
	}
	if len(again.WebP) != 0 || len(again.Fallback) != len(res.Fallback) {
		t.Errorf("cached result differs: webp %d, fallback %d (want 0, %d)", len(again.WebP), len(again.Fallback), len(res.Fallback))
	}
}
