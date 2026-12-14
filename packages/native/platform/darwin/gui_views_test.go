//go:build darwin

package darwin

import (
	"io"
	"net/http"
	"testing"
	"time"

	"github.com/ebitengine/purego/objc"

	"github.com/kratejs/krate/packages/native/platform/caps"
)

// GUI tests of several views in one window. They run with the other GUI tests
// (KRATE_NATIVE_GUI=1) in the CI native job on macos-latest. The layout arithmetic they rely on is unit-tested in
// platform/caps.

type viewPing struct {
	tag  string
	view caps.ViewRef
	ok   bool
}

var viewPings = make(chan viewPing, 32)

// withViewPing wraps h: a request for /viewping answers with a small page and
// reports the native view it came from.
func withViewPing(h http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path == "/viewping" {
			v, ok := caps.ViewOf(r)
			viewPings <- viewPing{tag: r.URL.Query().Get("tag"), view: v, ok: ok}
			w.Header().Set("Content-Type", "text/html; charset=utf-8")
			_, _ = io.WriteString(w, "<!doctype html><title>viewping</title><body>ping")
			return
		}
		h.ServeHTTP(w, r)
	})
}

func waitViewPing(t *testing.T, tag string) viewPing {
	t.Helper()
	deadline := time.After(30 * time.Second)
	for {
		select {
		case p := <-viewPings:
			if p.tag == tag {
				return p
			}
		case <-deadline:
			t.Fatalf("no request from the view tagged %q within 30s", tag)
		}
	}
}

func TestFixedLayoutReusesViews(t *testing.T) {
	requireGUI(t)
	w, err := guiApp.NewWindow(WindowOptions{Width: 960, Height: 600, Path: "/blank", Offscreen: true})
	if err != nil {
		t.Fatal(err)
	}
	defer w.Close()
	add := func() caps.ViewRef {
		t.Helper()
		ref, err := w.AddView(caps.ViewOptions{Path: "/blank"})
		if err != nil {
			t.Fatal(err)
		}
		return ref
	}
	left, center, right, bar := w.PrimaryView(), add(), add(), add()
	set := func(hidden, bottom bool) {
		t.Helper()
		l := &caps.LayoutNode{View: left, Width: 260, MinWidth: 200}
		r := &caps.LayoutNode{View: right, Width: 280, MinWidth: 220}
		if hidden {
			l.Width, r.Width, l.MinWidth, r.MinWidth = 1, 1, 0, 0
		}
		body := &caps.LayoutNode{Axis: caps.Horizontal, First: l,
			Second: &caps.LayoutNode{Axis: caps.Horizontal, First: caps.Leaf(center), Second: r}}
		layout := &caps.LayoutNode{Axis: caps.Vertical, First: &caps.LayoutNode{View: bar, Height: 40}, Second: body}
		if bottom {
			layout.First, layout.Second = layout.Second, layout.First
		}
		if err := w.SetLayout(layout); err != nil {
			t.Fatal(err)
		}
	}
	check := func(l, r, middle float64) {
		t.Helper()
		var got [4]float64
		runOnMain(func() {
			w.root.Send(sel("layoutSubtreeIfNeeded"))
			size := func(ref caps.ViewRef) nsSize {
				return objc.Send[nsRect](w.viewByRef(ref).web, sel("frame")).Size
			}
			got = [4]float64{size(left).Width, size(right).Width, size(center).Width, size(bar).Height}
		})
		if want := [4]float64{l, r, middle, 40}; got != want {
			t.Errorf("left, right, center and bar sizes = %v, want %v", got, want)
		}
	}
	set(false, false)
	check(260, 280, 420)
	for i := range 6 {
		set(true, i%2 == 0)
		set(false, i%2 == 0)
	}
	check(260, 280, 420)
	set(true, false)
	check(1, 1, 958)
	w.SetSize(1080, 650)
	set(false, true)
	check(260, 280, 540)

	// Only this layout's minimums may remain on the reused web views.
	var stale int
	runOnMain(func() {
		for _, v := range w.liveViews() {
			cs := v.web.Send(sel("constraints"))
			for i := range objc.Send[uint](cs, sel("count")) {
				c := cs.Send(sel("objectAtIndex:"), i)
				if c.Send(sel("firstItem")) == v.web && c.Send(sel("secondItem")) == 0 &&
					objc.Send[int](c, sel("relation")) == 0 && objc.Send[float32](c, sel("priority")) == nsLayoutPriorityNearRequired {
					stale++
				}
			}
		}
	})
	if stale != 0 {
		t.Fatalf("%d fixed-size constraints accumulated on reused web views", stale)
	}
}
