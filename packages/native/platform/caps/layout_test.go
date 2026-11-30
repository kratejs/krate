package caps

import (
	"strings"
	"testing"
)

// titleBarLayout is a 40px title bar over a sidebar and a content pane.
func titleBarLayout() *LayoutNode {
	return &LayoutNode{Axis: Vertical,
		First: &LayoutNode{View: 1, Height: 40},
		Second: &LayoutNode{Axis: Horizontal, Ratio: 0.25,
			First:  &LayoutNode{View: 2, MinWidth: 100},
			Second: Leaf(3)}}
}

func TestArrangeSplit(t *testing.T) {
	root := &LayoutNode{Axis: Horizontal, Ratio: 0.25, First: Leaf(1), Second: Leaf(2)}
	a := Arrange(root, Rect{W: 406, H: 300}, 6)
	if len(a.Panes) != 2 || len(a.Dividers) != 1 {
		t.Fatalf("arrangement %+v", a)
	}
	if a.Panes[0].Rect != (Rect{0, 0, 100, 300}) || a.Panes[1].Rect != (Rect{106, 0, 300, 300}) {
		t.Errorf("panes %+v", a.Panes)
	}
	if a.Dividers[0].Rect != (Rect{100, 0, 6, 300}) {
		t.Errorf("divider %+v", a.Dividers[0])
	}
}

func TestArrangeFixedPane(t *testing.T) {
	root := titleBarLayout()
	if err := root.Validate([]ViewRef{1, 2, 3}); err != nil {
		t.Fatal(err)
	}
	for _, size := range []Rect{{W: 800, H: 600}, {W: 1200, H: 900}, {W: 500, H: 300}} {
		a := Arrange(root, size, 6)
		if len(a.Panes) != 3 {
			t.Fatalf("panes %+v", a.Panes)
		}
		// The title bar keeps its height, and the content starts right below
		// it: no divider, no gap.
		if a.Panes[0].Rect != (Rect{0, 0, size.W, 40}) {
			t.Errorf("%dx%d: title bar %+v", size.W, size.H, a.Panes[0].Rect)
		}
		for _, p := range a.Panes[1:] {
			if p.Rect.Y != 40 || p.Rect.H != size.H-40 {
				t.Errorf("%dx%d: pane %+v does not fill the rest", size.W, size.H, p)
			}
		}
		if len(a.Dividers) != 1 || a.Dividers[0].Path != "1" {
			t.Errorf("%dx%d: only the inner split has a divider: %+v", size.W, size.H, a.Dividers)
		}
		if _, ok := a.HitDivider(size.W/2, 40, 3); ok {
			t.Errorf("%dx%d: the edge of a fixed pane is not a divider", size.W, size.H)
		}
	}
	// A window smaller than the fixed size gives it all the room there is.
	a := Arrange(root, Rect{W: 300, H: 30}, 6)
	if a.Panes[0].Rect.H != 30 || a.Panes[1].Rect.H != 0 {
		t.Errorf("tiny window: %+v", a.Panes)
	}
}

func TestArrangeFixedSecondHalf(t *testing.T) {
	root := &LayoutNode{Axis: Horizontal, First: Leaf(1), Second: &LayoutNode{View: 2, Width: 250}}
	a := Arrange(root, Rect{X: 10, Y: 5, W: 1000, H: 400}, 6)
	if a.Panes[0].Rect != (Rect{10, 5, 750, 400}) || a.Panes[1].Rect != (Rect{760, 5, 250, 400}) {
		t.Errorf("panes %+v", a.Panes)
	}
	if len(a.Dividers) != 0 {
		t.Errorf("dividers %+v", a.Dividers)
	}
}

func TestMinSizeFixed(t *testing.T) {
	w, h := MinSize(titleBarLayout(), 6)
	if w != 106 || h != 40 {
		t.Errorf("MinSize = %dx%d, want 106x40", w, h)
	}
}

func TestDragFixedSplit(t *testing.T) {
	root := titleBarLayout()
	bounds := Rect{W: 800, H: 600}
	if _, err := DragTo(root, bounds, 6, "", 100); err == nil || !strings.Contains(err.Error(), "fixed") {
		t.Errorf("dragging a fixed split: %v", err)
	}
	// The inner split still drags, measured below the title bar.
	r, err := root.Drag(bounds, 6, "1", 203)
	if err != nil {
		t.Fatal(err)
	}
	a := Arrange(root, bounds, 6)
	if a.Panes[1].Rect.W != 200 {
		t.Errorf("after the drag (ratio %v) the sidebar is %+v", r, a.Panes[1].Rect)
	}
}

func TestValidateFixed(t *testing.T) {
	for _, tc := range []struct {
		root *LayoutNode
		want string
	}{
		{&LayoutNode{View: 1, Height: 40}, "height fixes"},
		{&LayoutNode{Axis: Horizontal, First: &LayoutNode{View: 1, Height: 40}, Second: Leaf(2)}, "height fixes"},
		{&LayoutNode{Axis: Vertical, First: &LayoutNode{View: 1, Width: 40}, Second: Leaf(2)}, "width fixes"},
		{&LayoutNode{Axis: Vertical, First: &LayoutNode{View: 1, Height: 40}, Second: &LayoutNode{View: 2, Height: 40}}, "only one half"},
		{&LayoutNode{Axis: Vertical, First: &LayoutNode{View: 1, Height: -1}, Second: Leaf(2)}, "negative"},
		{&LayoutNode{Axis: Vertical, Height: 40, First: Leaf(1), Second: Leaf(2)}, "not of a split"},
	} {
		if err := tc.root.Validate([]ViewRef{1, 2}); err == nil || !strings.Contains(err.Error(), tc.want) {
			t.Errorf("Validate: %v, want an error with %q", err, tc.want)
		}
	}
	ok := &LayoutNode{Axis: Vertical, First: &LayoutNode{View: 1, Height: 40, MinWidth: 10}, Second: Leaf(2)}
	if err := ok.Validate([]ViewRef{1, 2}); err != nil {
		t.Errorf("a fixed title bar: %v", err)
	}
}

func TestRemoveLeafDropsStrayFixedSize(t *testing.T) {
	out, err := RemoveLeaf(&LayoutNode{Axis: Vertical, First: &LayoutNode{View: 1, Height: 40}, Second: Leaf(2)}, 2)
	if err != nil {
		t.Fatal(err)
	}
	if !out.IsLeaf() || out.Height != 0 {
		t.Errorf("the remaining pane keeps a fixed height outside a split: %+v", out)
	}
	if err := out.Validate([]ViewRef{1}); err != nil {
		t.Error(err)
	}
	// Splitting a fixed pane across the other axis drops its fixed size too.
	in := &LayoutNode{Axis: Vertical, First: &LayoutNode{View: 1, Height: 40}, Second: Leaf(2)}
	out, err = SplitLeaf(in, 1, 3, ViewOptions{Axis: Horizontal})
	if err != nil {
		t.Fatal(err)
	}
	if err := out.Validate([]ViewRef{1, 2, 3}); err != nil {
		t.Errorf("after SplitLeaf: %v", err)
	}
}
