// A Go host for the tests of the Rust shell: the functions of
// gohosttest.ChildSource, and one that takes a picture of a page. Build it with
//
//	go build -C crates/krate-shell/tests/gohost -o <file> .
package main

import (
	"bytes"
	"fmt"
	"image/png"
	"time"

	"github.com/kratejs/krate/packages/native/gohost"
	"github.com/kratejs/krate/packages/native/krate"
	"github.com/kratejs/krate/packages/native/scheme"
	"github.com/kratejs/krate/packages/native/sdk/offscreen"
	"github.com/kratejs/krate/packages/native/sdk/window"
	"github.com/kratejs/krate/packages/native/wire"
)

// picture opens the page in a window nobody sees and tells the color in the
// middle of it, once the page has drawn.
func picture() (string, error) {
	id, err := offscreen.Open(offscreen.OpenOptions{Path: "/", Width: 200, Height: 100})
	if err != nil {
		return "", err
	}
	defer (&window.Window{ID: id}).Close()
	last := ""
	for range 100 {
		f, err := offscreen.Capture(id, offscreen.CaptureOptions{})
		if err != nil {
			return "", err
		}
		img, err := png.Decode(bytes.NewReader(f.Data))
		if err != nil {
			return "", err
		}
		size := img.Bounds().Size()
		r, g, b, _ := img.At(size.X/2, size.Y/2).RGBA()
		last = fmt.Sprintf("%s %v %d %d %d", f.Format, size.X == f.Width && size.X >= 200, r>>14, g>>14, b>>14)
		if r>>14 != 3 || g>>14 != 3 {
			break
		}
		time.Sleep(50 * time.Millisecond)
	}
	return last, nil
}

func main() {
	count := krate.NewSignal[int64](10)
	gohost.Serve(func(r *scheme.Registry) {
		r.Func("t.Picture", func(ctx krate.Ctx, a *wire.Decoder, out *wire.Encoder) error {
			if err := a.BeginArray(); err != nil {
				return err
			}
			if err := a.EndArray(); err != nil {
				return err
			}
			told, err := picture()
			if err != nil {
				return err
			}
			out.String(told)
			return nil
		})
		r.Func("t.Version", func(ctx krate.Ctx, a *wire.Decoder, out *wire.Encoder) error {
			if err := a.BeginArray(); err != nil {
				return err
			}
			if err := a.EndArray(); err != nil {
				return err
			}
			out.String("v1")
			return nil
		})
		r.Func("t.Add", func(ctx krate.Ctx, a *wire.Decoder, out *wire.Encoder) error {
			if err := a.BeginArray(); err != nil {
				return err
			}
			x, err := a.Int()
			if err != nil {
				return err
			}
			y, err := a.Int()
			if err != nil {
				return err
			}
			if err := a.EndArray(); err != nil {
				return err
			}
			out.Int(x + y)
			return nil
		})
		r.Func("t.Rev", func(ctx krate.Ctx, a *wire.Decoder, out *wire.Encoder) error {
			if err := a.BeginArray(); err != nil {
				return err
			}
			b, err := a.Bytes()
			if err != nil {
				return err
			}
			if err := a.EndArray(); err != nil {
				return err
			}
			rev := make([]byte, len(b))
			for i := range b {
				rev[len(b)-1-i] = b[i]
			}
			out.Bytes(rev)
			return nil
		})
		r.Func("t.Wait", func(ctx krate.Ctx, a *wire.Decoder, out *wire.Encoder) error {
			<-ctx.Done()
			return ctx.Err()
		})
		r.Func("t.Bump", func(ctx krate.Ctx, a *wire.Decoder, out *wire.Encoder) error {
			count.Update(func(v int64) int64 { return v + 1 })
			out.Null()
			return nil
		})
		r.Stream("t.Count", func(ctx krate.Ctx, a *wire.Decoder, emit func(func(*wire.Encoder)) error) error {
			if err := a.BeginArray(); err != nil {
				return err
			}
			n, err := a.Int()
			if err != nil {
				return err
			}
			if err := a.EndArray(); err != nil {
				return err
			}
			for i := int64(0); i < n; i++ {
				if err := emit(func(e *wire.Encoder) { e.Int(i) }); err != nil {
					return err
				}
			}
			return nil
		})
		r.Signal("t.Count", scheme.SignalOf(count, func(e *wire.Encoder, v int64) { e.Int(v) }))
	})
}
