package build

import (
	"io/fs"
	"os"
	"path/filepath"
	"slices"
)

// walkOutputFiles reads sibling directories concurrently. Large static builds
// often contain thousands of directories with one index.html each. Keep the
// visitor serial and in filepath.WalkDir order so callers can append directly
// to manifests and work queues. As with WalkDir, don't descend into symlinks.
func walkOutputFiles(root string, visit func(path string, d fs.DirEntry) error, skipDirs ...string) error {
	info, err := os.Lstat(root)
	if err != nil {
		return err
	}
	if !info.IsDir() {
		return visit(root, fs.FileInfoToDirEntry(info))
	}
	type directory struct {
		path       string
		entries    []fs.DirEntry
		firstChild int
	}
	dirs := []directory{{path: root}}
	// Read one level at a time. The child directories of each parent occupy
	// a contiguous range, in the lexicographic order returned by os.ReadDir.
	for lo := 0; lo < len(dirs); {
		hi := len(dirs)
		read := func(i int) error {
			dir := &dirs[lo+i]
			entries, err := os.ReadDir(dir.path)
			if err != nil {
				return err
			}
			if len(skipDirs) > 0 {
				entries = slices.DeleteFunc(entries, func(e fs.DirEntry) bool { return e.IsDir() && slices.Contains(skipDirs, e.Name()) })
			}
			dir.entries = entries
			return nil
		}
		if hi-lo == 1 {
			err = read(0)
		} else {
			err = parallel(hi-lo, read)
		}
		if err != nil {
			return err
		}
		for i := lo; i < hi; i++ {
			dirs[i].firstChild = len(dirs)
			for _, e := range dirs[i].entries {
				if e.IsDir() {
					dirs = append(dirs, directory{path: filepath.Join(dirs[i].path, e.Name())})
				}
			}
		}
		lo = hi
	}
	var walk func(directory) error
	walk = func(dir directory) error {
		child := dir.firstChild
		for _, e := range dir.entries {
			if e.IsDir() {
				if err := walk(dirs[child]); err != nil {
					return err
				}
				child++
			} else if err := visit(filepath.Join(dir.path, e.Name()), e); err != nil {
				return err
			}
		}
		return nil
	}
	return walk(dirs[0])
}
