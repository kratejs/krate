package windows

import "github.com/kratejs/krate/packages/native/platform/caps"

// The colors a window paints where no webview covers it: the background of
// the client area and the line in the middle of each divider gap. They follow
// the window's effective theme, close to what Windows 11 apps use (the window
// background and the low-contrast divider stroke of the Fluent palette). Pure;
// tested on every OS.

var (
	lightBackground = caps.RGBA{R: 0xF3, G: 0xF3, B: 0xF3, A: 0xFF}
	lightDivider    = caps.RGBA{R: 0xE0, G: 0xE0, B: 0xE0, A: 0xFF}
	darkBackground  = caps.RGBA{R: 0x20, G: 0x20, B: 0x20, A: 0xFF}
	darkDivider     = caps.RGBA{R: 0x3A, G: 0x3A, B: 0x3A, A: 0xFF}
	white           = caps.RGBA{R: 0xFF, G: 0xFF, B: 0xFF, A: 0xFF}
)

// windowColors returns the background and divider line colors of a window.
func windowColors(dark bool) (background, line caps.RGBA) {
	if dark {
		return darkBackground, darkDivider
	}
	return lightBackground, lightDivider
}

// webviewBackground is the DefaultBackgroundColor of a controller: what shows
// before a page paints, while it resizes, and behind a page that sets no
// background. Glass windows keep it transparent; a light window keeps
// WebView2's white, a dark one gets the dark window background so a resize
// does not flash white.
func webviewBackground(dark, glass bool) caps.RGBA {
	switch {
	case glass:
		return caps.RGBA{}
	case dark:
		return darkBackground
	}
	return white
}

// lineWidth is the thickness of a divider line in device pixels: one
// device-independent pixel, rounded down, at least one pixel.
func lineWidth(dpi int) int {
	if dpi <= 0 {
		dpi = 96
	}
	return max(1, dpi/96)
}

// dividerLine is the line drawn in the middle of a divider gap.
func dividerLine(d caps.Divider, dpi int) caps.Rect {
	t := lineWidth(dpi)
	r := d.Rect
	if d.Axis == caps.Horizontal {
		t = min(t, r.W)
		return caps.Rect{X: r.X + (r.W-t)/2, Y: r.Y, W: t, H: r.H}
	}
	t = min(t, r.H)
	return caps.Rect{X: r.X, Y: r.Y + (r.H-t)/2, W: r.W, H: t}
}
