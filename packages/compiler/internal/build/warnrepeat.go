package build

import (
	"fmt"
	"io"
	"regexp"
	"strings"
	"sync"
)

// repeatFilter lets the first copy of a message through and counts the
// identical copies that follow, so a problem shared by many pages (one island
// in a layout, one bad import) is printed once with a count instead of once
// per page.
type repeatFilter struct {
	mu    sync.Mutex
	seen  map[string]*repeatEntry
	order []string
}

type repeatEntry struct {
	label string
	more  int
}

// first reports whether key has not been seen since the last reset. label
// names the message in the summary.
func (f *repeatFilter) first(key, label string) bool {
	f.mu.Lock()
	defer f.mu.Unlock()
	if e, ok := f.seen[key]; ok {
		e.more++
		return false
	}
	if f.seen == nil {
		f.seen = map[string]*repeatEntry{}
	}
	f.seen[key] = &repeatEntry{label: label}
	f.order = append(f.order, key)
	return true
}

// flush writes one line for every message that was repeated, and forgets all
// messages.
func (f *repeatFilter) flush(w io.Writer) {
	f.mu.Lock()
	seen, order := f.seen, f.order
	f.seen, f.order = nil, nil
	f.mu.Unlock()
	for _, k := range order {
		if e := seen[k]; e.more > 0 {
			fmt.Fprintf(w, "  note: %s repeated %d more %s (identical copies hidden)\n", e.label, e.more, plural(e.more, "time", "times"))
		}
	}
}

var couldNotResolveRe = regexp.MustCompile(`Could not resolve "([^"]+)"`)

// summarizeBundleError shortens a bundler failure for a warning: the
// "Could not resolve" lines (one per unresolved module, often dozens of Node
// built-ins) collapse into one line naming the modules, and at most three
// other lines are kept.
func summarizeBundleError(msg string) string {
	var other, mods []string
	seen := map[string]bool{}
	for _, line := range strings.Split(msg, "\n") {
		line = strings.TrimSpace(line)
		if line == "" || strings.HasPrefix(line, "bundling external React island:") {
			continue
		}
		if m := couldNotResolveRe.FindStringSubmatch(line); m != nil {
			if !seen[m[1]] {
				seen[m[1]] = true
				mods = append(mods, m[1])
			}
			continue
		}
		other = append(other, line)
	}
	if len(other) > 3 {
		other = append(other[:3], fmt.Sprintf("(%d more errors)", len(other)-3))
	}
	if len(mods) > 0 {
		shown := mods
		more := ""
		if len(shown) > 6 {
			more = fmt.Sprintf(" and %d more", len(shown)-6)
			shown = shown[:6]
		}
		other = append(other, "could not resolve "+strings.Join(shown, ", ")+more+" (modules for a server or Node runtime cannot be bundled for the browser)")
	}
	return strings.Join(other, "; ")
}
