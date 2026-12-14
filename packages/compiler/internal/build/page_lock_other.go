//go:build !darwin && !linux && !freebsd && !openbsd && !netbsd && !dragonfly && !windows

package build

import "os"

// Keep reading existing entries on platforms without a cache writer lock.
func lockPageCache(*os.File) bool { return false }

func unlockPageCache(file *os.File) {

	_ = file.Close()
}
