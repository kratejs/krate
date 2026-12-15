package build

import "os"

// Without a verified single-link count, republish an independent file.
func reusePublicAsset(old, target string, data []byte) bool { return false }

func reusePublicDirectory(src, old, target string, before os.FileInfo) ([]string, bool) {
	return nil, false
}
