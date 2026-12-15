//go:build !windows && !darwin

package build

import "os"

func movePublicAsset(old, target string) bool {
	if _, err := os.Lstat(target); !os.IsNotExist(err) {
		return false
	}
	return os.Rename(old, target) == nil
}
