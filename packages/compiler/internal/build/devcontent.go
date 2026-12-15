package build

import (
	"crypto/sha256"
	"errors"
	"hash"
	"io"
	"os"
	"path/filepath"
	"strings"

	"github.com/kratejs/krate/packages/compiler/internal/markdown"
)

// Keep the original digest separate from the mutable watch cursor. A
// watcher may have observed a save before the next render starts.
type renderedMarkdown struct {
	digest [sha256.Size]byte
	html   string
}

// Content is read before Watch subscribes. Editors can also replace the file
// under a native watch. Keep the identity observed at read time, not at
// subscription time, so a save during either gap can be reconciled.
type devContentInputs struct {
	roots     []string
	files     []devContentFile
	known     map[string]int // index in files plus one
	published bool
	cursor    int
	rendered  map[string]renderedMarkdown
	config    markdown.Config
	base      string
	reused    int

	// Reuse the read buffer across entries. A large article can span ticks
	// without holding a file descriptor open across edits or rebuilds.
	buf     []byte
	partial hash.Hash
	offset  int64
}

type devContentFile struct {
	path     string
	info     os.FileInfo
	digest   [sha256.Size]byte
	parsedOK bool
}

func (d *devContentInputs) record(path string) *devContentFile {
	if d == nil {
		return nil
	}
	if d.known[path] != 0 {
		return nil
	}
	info, err := os.Lstat(path)
	if err != nil && !errors.Is(err, os.ErrNotExist) {
		return nil
	}
	if info != nil && !info.IsDir() && !info.Mode().IsRegular() {
		return nil
	}
	if d.known == nil {
		d.known = make(map[string]int)
	}
	d.files = append(d.files, devContentFile{path: path, info: info})
	d.known[path] = len(d.files)
	return &d.files[len(d.files)-1]
}

// Hash the bytes already in the parser's hands. Rereading the file here
// could associate an earlier compilation with the next edit's digest.
func (f *devContentFile) parsed(src []byte) {
	if f != nil {
		f.digest = sha256.Sum256(src)
		f.parsedOK = true
	}
}

const devContentReadBudget = 2 << 20

func (f *devContentFile) sameMetadata(info os.FileInfo) bool {
	return info != nil && f.info != nil && os.SameFile(f.info, info) && info.ModTime().Equal(f.info.ModTime()) && info.Size() == f.info.Size()
}

// A native event can arrive after a recovery scan has already rebuilt
// exactly these bytes. Never deduplicate a failed build, an unverified
// observation, an oversized input, or a new version at the same path.
func (d *devContentInputs) alreadyPublished(path string) bool {
	if d == nil || !d.published || d.known[path] == 0 {
		return false
	}
	f := &d.files[d.known[path]-1]
	if !f.parsedOK || f.info == nil || f.info.Size() > devContentReadBudget {
		return false
	}
	info, err := os.Lstat(path)
	if err != nil || !info.Mode().IsRegular() || !f.sameMetadata(info) {
		return false
	}
	file, err := os.Open(path)
	if err != nil {
		return false
	}
	defer func() { _ = file.Close() }()
	digest := sha256.New()
	n, err := io.Copy(digest, io.LimitReader(file, info.Size()+1))
	return err == nil && n == info.Size() && [sha256.Size]byte(digest.Sum(nil)) == f.digest
}

// compareBytes checks a file whose identity, length and mtime all match.
// One tick reads at most devContentReadBudget bytes across the whole site.
func (d *devContentInputs) compareBytes(f *devContentFile, remaining *int) (changed, complete bool) {
	size := f.info.Size()
	n := int(min(int64(*remaining), size-d.offset))
	if cap(d.buf) < n {
		d.buf = make([]byte, max(n, 32<<10))
	}
	part := d.buf[:n]
	file, err := os.Open(f.path)
	if err != nil {
		return false, true // retry this entry on the next rotation
	}
	defer func() { _ = file.Close() }()
	*remaining -= n
	if _, err := file.ReadAt(part, d.offset); err != nil {
		return false, true
	}
	var sum [sha256.Size]byte
	if int64(n) == size {
		sum = sha256.Sum256(part)
	} else {
		if d.partial == nil {
			d.partial = sha256.New()
		}
		_, _ = d.partial.Write(part)
		d.offset += int64(n)
		if d.offset < size {
			return false, false
		}
		copy(sum[:], d.partial.Sum(nil))
	}
	changed = f.digest != sum
	f.digest = sum
	return changed, true
}

func (d *devContentInputs) contains(path string) bool {
	if d == nil {
		return false
	}
	switch strings.ToLower(filepath.Ext(path)) {
	case ".md", ".mdx":
		for _, dir := range d.roots {
			if isWithin(path, dir) {
				return true
			}
		}
	}
	return false
}

// Bound idle work even on a large site. A real build replaces this snapshot.
// Mark a reported observation once to avoid retry loops on compilation errors.
func (d *devContentInputs) reconcile(budget int) []string {
	if d == nil {
		return nil
	}
	var changes []string
	remaining := devContentReadBudget
	for range min(len(d.files), budget) {
		if remaining == 0 {
			break
		}
		f := &d.files[d.cursor]
		info, err := os.Lstat(f.path)
		same := f.sameMetadata(info)
		if same && info.Mode().IsRegular() && f.parsedOK {
			changed, complete := d.compareBytes(f, &remaining)
			if !complete {
				break
			}
			if changed {
				changes = append(changes, f.path)
			}
		}
		d.partial, d.offset = nil, 0
		d.cursor = (d.cursor + 1) % len(d.files)
		if err != nil && !errors.Is(err, os.ErrNotExist) {
			continue
		}
		if info == nil && f.info == nil {
			continue
		}
		if same && (info == nil || !info.IsDir()) {
			continue
		}
		// Enumerate directories even when metadata appears unchanged: on
		// Windows NTFS directory Size is 0 and ModTime has ~15.6 ms
		// granularity, so a new entry created right after an ignored file can
		// leave the directory's metadata identical.
		if info != nil && info.IsDir() && f.info != nil && f.info.IsDir() && os.SameFile(f.info, info) {
			children, err := os.ReadDir(f.path)
			if err != nil {
				continue
			}
			for _, child := range children {
				if strings.HasPrefix(child.Name(), ".") {
					continue
				}
				p := filepath.Join(f.path, child.Name())
				if d.known[p] == 0 && (child.IsDir() || d.contains(p)) {
					changes = append(changes, p)
					break // One new child is enough to rediscover the whole collection.
				}
			}
		} else {
			changes = append(changes, f.path)
		}
		f.info = info
		f.parsedOK = false // the next full build records the new bytes
	}
	if len(changes) != 0 {
		// Some cursor digests now describe pending observations.
		d.published = false
	}
	return changes
}
