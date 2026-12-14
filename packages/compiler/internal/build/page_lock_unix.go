//go:build darwin || linux || freebsd || openbsd || netbsd || dragonfly

package build

import (
	"os"

	"golang.org/x/sys/unix"
)

func lockPageCache(file *os.File) bool {
	return unix.Flock(int(file.Fd()), unix.LOCK_EX|unix.LOCK_NB) == nil
}

func unlockPageCache(file *os.File) {
	_ = unix.Flock(int(file.Fd()), unix.LOCK_UN)
	_ = file.Close()
}
