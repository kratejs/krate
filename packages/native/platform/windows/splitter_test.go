package windows

import (
	"testing"

	"github.com/kratejs/krate/packages/native/platform/caps"
)

func titleBarSplitter(dpi int) *splitter {
	return &splitter{
		layout: &caps.LayoutNode{Axis: caps.Vertical,
			First: &caps.LayoutNode{View: 1, Height: 40},
			Second: &caps.LayoutNode{Axis: caps.Horizontal, Ratio: 0.25,
				First: caps.Leaf(2), Second: caps.Leaf(3)}},
		bounds: caps.Rect{W: 1200, H: 900},
		dpi:    dpi,
	}
}

func TestSplitterFixedPaneScales(t *testing.T) {
	for _, tc := range []struct{ dpi, bar int }{{96, 40}, {144, 60}, {192, 80}} {
		s := titleBarSplitter(tc.dpi)
		a := s.arrange()
		if a.Panes[0].Rect != (caps.Rect{W: 1200, H: tc.bar}) {
			t.Errorf("dpi %d: title bar %+v, want %d pixels tall", tc.dpi, a.Panes[0].Rect, tc.bar)
		}
		if a.Panes[1].Rect.Y != tc.bar {
			t.Errorf("dpi %d: content starts at %d, want right below the bar", tc.dpi, a.Panes[1].Rect.Y)
		}
		// No grab zone at the bottom edge of the title bar.
		if s.press(600, tc.bar) || s.cursor(600, tc.bar) != cursorArrow {
			t.Errorf("dpi %d: the edge of the fixed pane can be dragged", tc.dpi)
		}
		s.release()
	}
}

func TestSplitterDragInnerDivider(t *testing.T) {
	s := titleBarSplitter(96)
	d := s.arrange().Dividers
	if len(d) != 1 {
		t.Fatalf("dividers %+v", d)
	}
	x, y := d[0].Rect.X+1, 400
	if s.cursor(x, y) != cursorSizeWE || !s.press(x, y) {
		t.Fatal("the inner divider does not grab")
	}
	if !s.move(500, y) {
		t.Fatal("the drag did not move the divider")
	}
	if s.move(500, y) {
		t.Error("a move to the same place reported a change")
	}
	s.release()
	if got := s.arrange().Panes[1].Rect.W; got != 497 {
		t.Errorf("sidebar is %d wide after the drag, want 497", got)
	}
}

func TestPlacementOnlyMoved(t *testing.T) {
	s := titleBarSplitter(96)
	var p placement
	moved, repaint := p.update(s.arrange())
	if len(moved) != 3 || !repaint {
		t.Fatalf("first placement: %d moved, repaint %v", len(moved), repaint)
	}
	if moved, repaint = p.update(s.arrange()); len(moved) != 0 || repaint {
		t.Errorf("same arrangement again: %+v, repaint %v", moved, repaint)
	}
	// Dragging the inner divider leaves the title bar alone.
	s.press(s.arrange().Dividers[0].Rect.X+1, 400)
	s.move(700, 400)
	s.release()
	moved, repaint = p.update(s.arrange())
	if len(moved) != 2 || !repaint {
		t.Fatalf("after a drag: %+v, repaint %v", moved, repaint)
	}
	for _, m := range moved {
		if m.View == 1 {
			t.Error("the title bar was placed again although it did not move")
		}
	}
	// A recreated controller is placed again.
	p.forget(1)
	if moved, _ = p.update(s.arrange()); len(moved) != 1 || moved[0].View != 1 {
		t.Errorf("after forget: %+v", moved)
	}
}

func TestWindowColors(t *testing.T) {
	lb, ll := windowColors(false)
	db, dl := windowColors(true)
	lum := func(c caps.RGBA) int { return int(c.R) + int(c.G) + int(c.B) }
	if lum(lb) < 3*0xE0 || lum(db) > 3*0x30 {
		t.Errorf("backgrounds: light %v, dark %v", lb, db)
	}
	// The line is close to the background: visible, low contrast.
	for _, pair := range [][2]caps.RGBA{{lb, ll}, {db, dl}} {
		d := lum(pair[0]) - lum(pair[1])
		if d < 0 {
			d = -d
		}
		if d < 3*0x08 || d > 3*0x30 {
			t.Errorf("line %v on %v: contrast %d", pair[1], pair[0], d)
		}
	}
	if c := webviewBackground(true, false); c != db {
		t.Errorf("dark webview background %v, want the window background", c)
	}
	if c := webviewBackground(false, false); c != (caps.RGBA{R: 255, G: 255, B: 255, A: 255}) {
		t.Errorf("light webview background %v, want white", c)
	}
	if c := webviewBackground(true, true); c.A != 0 {
		t.Errorf("glass webview background %v, want transparent", c)
	}
}

func TestDividerLine(t *testing.T) {
	v := caps.Divider{Axis: caps.Horizontal, Rect: caps.Rect{X: 100, Y: 0, W: 6, H: 300}}
	if got := dividerLine(v, 96); got != (caps.Rect{X: 102, Y: 0, W: 1, H: 300}) {
		t.Errorf("96 dpi: %+v", got)
	}
	v.Rect.W = 12
	if got := dividerLine(v, 192); got != (caps.Rect{X: 105, Y: 0, W: 2, H: 300}) {
		t.Errorf("192 dpi: %+v", got)
	}
	h := caps.Divider{Axis: caps.Vertical, Rect: caps.Rect{X: 0, Y: 50, W: 400, H: 9}}
	if got := dividerLine(h, 144); got != (caps.Rect{X: 0, Y: 54, W: 400, H: 1}) {
		t.Errorf("144 dpi: %+v", got)
	}
}
