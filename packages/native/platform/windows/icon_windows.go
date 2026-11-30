//go:build windows

package windows

// The app icon on the window class: the title bar, the taskbar button and
// Alt+Tab take it from there for every app window.

const (
	imageIcon = 1
	// appIconResource is the RT_GROUP_ICON id a release build links in (see
	// WindowsResources in the compiler's native/pkg).
	appIconResource = 1
)

var pLoadImageW = user32.NewProc("LoadImageW")

// classIcons returns the large and small class icons: the executable's icon
// resource at the system sizes when it has one, else Config.Icon (the PNG
// from app.json), else none (the system default). The icons live as long
// as the class, so they are never destroyed.
func (a *App) classIcons() (big, small uintptr) {
	bigPx, smallPx := iconMetric(smCxIcon), iconMetric(smCxSmIcon)
	big, _, _ = pLoadImageW.Call(a.hInst, appIconResource, imageIcon, uintptr(bigPx), uintptr(bigPx), 0)
	small, _, _ = pLoadImageW.Call(a.hInst, appIconResource, imageIcon, uintptr(smallPx), uintptr(smallPx), 0)
	if big != 0 || len(a.cfg.Icon) == 0 {
		return big, small
	}
	var err error
	if big, _, err = createHIconSized(a.cfg.Icon, bigPx); err != nil {
		logf("app icon: %v", err)
		return 0, 0
	}
	if small, _, err = createHIconSized(a.cfg.Icon, smallPx); err != nil {
		logf("app icon: %v", err)
		small = 0
	}
	return big, small
}
