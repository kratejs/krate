//go:build darwin

package darwin

import (
	"log"

	"github.com/ebitengine/purego/objc"
)

// bundleHasIcon reports whether the app runs from a bundle whose Info.plist
// names an icon. A release .app keeps that icon; a bare executable (the
// shell of `krate native dev`) has none and gets the app's.
func bundleHasIcon() bool {
	b := cls("NSBundle").Send(sel("mainBundle"))
	if b == 0 {
		return false
	}
	for _, k := range []string{"CFBundleIconFile", "CFBundleIconName"} {
		if b.Send(sel("objectForInfoDictionaryKey:"), nsString(k)) != 0 {
			return true
		}
	}
	return false
}

// setDockIcon makes png the application icon: the dock tile, the app
// switcher and the standard About panel.
func setDockIcon(nsApp objc.ID, png []byte) {
	data := cls("NSData").Send(sel("dataWithBytes:length:"), &png[0], uint(len(png)))
	img := cls("NSImage").Send(sel("alloc")).Send(sel("initWithData:"), data)
	if img == 0 {
		log.Printf("krate/native: app icon: AppKit could not decode the PNG")
		return
	}
	nsApp.Send(sel("setApplicationIconImage:"), img)
	release(img)
}
