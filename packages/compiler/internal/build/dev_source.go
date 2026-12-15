package build

import (
	"errors"
	"os"
)

// A native watch can stay attached to a replaced file after an atomic save.
// Recheck recently edited sources by path, including after a failed build.
// Use a bounded working set so a long dev session cannot grow the idle scan.
const devSourceSlots = 128

type devSources struct {
	entries []devSource
	cursor  int
}

type devSource struct {
	path   string
	info   os.FileInfo
	digest string
}

func (s *devSources) observe(path string) {
	if !trackedFile(path) {
		return
	}
	info, err := os.Lstat(path)
	if err != nil && !errors.Is(err, os.ErrNotExist) {
		return
	}
	if info != nil && !info.Mode().IsRegular() {
		return
	}
	f := devSource{path: path, info: info}
	if info != nil && info.Size() <= devContentReadBudget {
		f.digest = devFileFingerprint(path).digest
	}
	for i := range s.entries {
		if s.entries[i].path == path {
			copy(s.entries[i:], s.entries[i+1:])
			s.entries[len(s.entries)-1] = f
			return
		}
	}
	if len(s.entries) < devSourceSlots {
		s.entries = append(s.entries, f)
	} else {
		copy(s.entries, s.entries[1:])
		s.entries[len(s.entries)-1] = f
	}
}

// Oversized files use identity and metadata only. Rotate after exhausting
// the byte budget so one large edit cannot starve the other paths.
func (s *devSources) reconcile() []string {
	var changed []string
	remaining := int64(devContentReadBudget)
	for range len(s.entries) {
		f := s.entries[s.cursor]
		now, err := os.Lstat(f.path)
		if err == nil && f.info != nil && os.SameFile(f.info, now) && f.info.Size() == now.Size() && now.ModTime().Equal(f.info.ModTime()) {
			if now.Size() <= devContentReadBudget {
				if now.Size() > remaining {
					break
				}
				remaining -= now.Size()
				if digest := devFileFingerprint(f.path).digest; digest != "" && digest != f.digest {
					changed = append(changed, f.path)
				}
			}
		} else if (err == nil && now.Mode().IsRegular()) || (errors.Is(err, os.ErrNotExist) && f.info != nil) {
			changed = append(changed, f.path)
		}
		s.cursor = (s.cursor + 1) % len(s.entries)
	}
	return changed
}
