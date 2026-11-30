package build

import (
	"os"
	"path/filepath"

	"github.com/kratejs/krate/packages/compiler/internal/native/pkg"
	"github.com/kratejs/krate/packages/compiler/internal/pluginapi"
)

// nativeIconFile is the app icon inside the app directory (app.json "icon").
const nativeIconFile = "icon.png"

// nativeIconSize is the edge of that PNG: large enough for a 200% title bar,
// taskbar and dock, small enough not to weigh on the app directory.
const nativeIconSize = 256

// writeNativeIcon writes native.icons, resolved against root, to the app
// directory as a square PNG and returns its app.json path. It returns "" when
// no icon is configured. An icon outside the project or one that cannot be
// decoded is skipped with a note: packaging reports those as errors, and dev
// should still start.
func writeNativeIcon(root, icons, appDir string) (rel, note string, err error) {
	if icons == "" {
		return "", "", nil
	}
	src := icons
	if !filepath.IsAbs(src) {
		src = filepath.Join(root, src)
	}
	if !pluginapi.WithinRootEval(root, src) {
		return "", "native.icons " + icons + " is outside the project; the windows keep the default icon", nil
	}
	ic, lerr := pkg.LoadIcon(src, "")
	if lerr != nil {
		return "", "native.icons: " + lerr.Error() + "; the windows keep the default icon", nil
	}
	data, err := ic.PNG(nativeIconSize)
	if err != nil {
		return "", "", err
	}
	if err := os.WriteFile(filepath.Join(appDir, nativeIconFile), data, 0o644); err != nil {
		return "", "", err
	}
	return nativeIconFile, "", nil
}
