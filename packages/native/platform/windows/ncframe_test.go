package windows

import "testing"

func TestNCTop(t *testing.T) {
	// A normal window: the caption becomes client area.
	if got := ncTop(100, 900, 892, false); got != 100 {
		t.Errorf("normal: top %d, want 100", got)
	}
	// Maximized on a 1080p screen at 100%: the window is -8..1088 and the
	// default procedure leaves 8px of frame at the bottom and frame plus
	// caption (31px) at the top. Only the 8px of frame stays off-screen.
	if got := ncTop(-8, 1088, 1080, true); got != 0 {
		t.Errorf("maximized: top %d, want 0", got)
	}
	// 150%: an 11px frame.
	if got := ncTop(-11, 1091, 1080, true); got != 0 {
		t.Errorf("maximized at 150%%: top %d, want 0", got)
	}
}
