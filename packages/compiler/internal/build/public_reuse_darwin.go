package build

import "golang.org/x/sys/unix"

// Preserve generated-file collision semantics without a separate lookup.
func movePublicAsset(old, target string) bool {
	return unix.RenameatxNp(unix.AT_FDCWD, old, unix.AT_FDCWD, target, unix.RENAME_EXCL) == nil
}
