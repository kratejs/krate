//go:build linux

package linux

import (
	"bytes"
	"image"
	"image/color"
	"image/png"
	"testing"
	"unsafe"

	"github.com/ebitengine/purego"
)

// TestGUIWindowIcon sets the app icon and reads it back from the
// _NET_WM_ICON property of a new window, which is what X11 title bars and
// task switchers show.
func TestGUIWindowIcon(t *testing.T) {
	needGUI(t)
	const size = 48
	img := image.NewNRGBA(image.Rect(0, 0, size, size))
	for y := 0; y < size; y++ {
		for x := 0; x < size; x++ {
			img.Set(x, y, color.NRGBA{R: 200, G: 40, B: 90, A: 255})
		}
	}
	var buf bytes.Buffer
	if err := png.Encode(&buf, img); err != nil {
		t.Fatal(err)
	}

	var setErr error
	guiApp.callMain(func() { setErr = guiApp.setDefaultIcon(buf.Bytes()) })
	if setErr != nil {
		t.Fatal(setErr)
	}
	gtk, err := purego.Dlopen("libgtk-3.so.0", rtldNow|rtldGlobal)
	if err != nil {
		t.Skip(err)
	}
	var clearDefault func(list uintptr)
	purego.RegisterLibFunc(&clearDefault, gtk, "gtk_window_set_default_icon_list")
	t.Cleanup(func() { guiApp.callMain(func() { clearDefault(0) }) })

	w := ext_newWin(t, "icon")

	gdk, err := purego.Dlopen("libgdk-3.so.0", rtldNow|rtldGlobal)
	if err != nil {
		t.Skip(err)
	}
	x11, err := purego.Dlopen("libX11.so.6", rtldNow|rtldGlobal)
	if err != nil {
		t.Skip(err)
	}
	if _, err := purego.Dlsym(gdk, "gdk_x11_window_get_xid"); err != nil {
		t.Skip("GDK has no X11 backend")
	}
	var (
		widgetWindow func(w uintptr) uintptr
		windowXID    func(gw uintptr) uintptr
		typeX11Win   func() uintptr
		typeCheck    func(inst, typ uintptr) int32
		xDisplay     func(d uintptr) uintptr
		defDisplay   func() uintptr
		internAtom   func(d uintptr, name string, onlyIfExists int32) uintptr
		getProp      func(d, w, prop uintptr, off, length int64, del int32, req uintptr, actType *uintptr, actFmt *int32, n, after *uint64, data *unsafe.Pointer) int32
		xFree        func(p unsafe.Pointer) int32
	)
	purego.RegisterLibFunc(&widgetWindow, gtk, "gtk_widget_get_window")
	purego.RegisterLibFunc(&windowXID, gdk, "gdk_x11_window_get_xid")
	purego.RegisterLibFunc(&typeX11Win, gdk, "gdk_x11_window_get_type")
	gobj, err := purego.Dlopen("libgobject-2.0.so.0", rtldNow|rtldGlobal)
	if err != nil {
		t.Skip(err)
	}
	purego.RegisterLibFunc(&typeCheck, gobj, "g_type_check_instance_is_a")
	purego.RegisterLibFunc(&xDisplay, gdk, "gdk_x11_display_get_xdisplay")
	purego.RegisterLibFunc(&defDisplay, gdk, "gdk_display_get_default")
	purego.RegisterLibFunc(&internAtom, x11, "XInternAtom")
	purego.RegisterLibFunc(&getProp, x11, "XGetWindowProperty")
	purego.RegisterLibFunc(&xFree, x11, "XFree")

	var (
		width, height uint64
		pixel         uint64
		items         uint64
		skip          string
	)
	guiApp.callMain(func() {
		gw := widgetWindow(w.win)
		if gw == 0 || typeCheck(gw, typeX11Win()) == 0 {
			skip = "the window is not an X11 window"
			return
		}
		dpy := xDisplay(defDisplay())
		atom := internAtom(dpy, "_NET_WM_ICON", 0)
		const xaCardinal = 6
		var after uint64
		var actTypeP uintptr
		var actFmt int32
		var data unsafe.Pointer
		if getProp(dpy, windowXID(gw), atom, 0, 1<<20, 0, xaCardinal, &actTypeP, &actFmt, &items, &after, &data) != 0 || data == nil {
			return
		}
		defer xFree(data)
		if actFmt != 32 || items < 3 {
			return
		}
		// Format 32 properties come back as C longs.
		longs := unsafe.Slice((*uint64)(data), items)
		width, height, pixel = longs[0], longs[1], longs[2]
	})
	if skip != "" {
		t.Skip(skip)
	}
	if width != size || height != size || items < 2+size*size {
		t.Fatalf("_NET_WM_ICON is %dx%d with %d items, want %dx%d", width, height, items, size, size)
	}
	if want := uint64(0xffc8285a); pixel&0xffffffff != want {
		t.Fatalf("first icon pixel is %#x, want %#x", pixel, want)
	}
}
