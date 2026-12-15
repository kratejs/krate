package build

import (
	"bytes"
	"net/http"
	"sync"
)

// Only anonymous, unconditional reads of an already served static document
// can use the last complete output. Navigations still need the gate because
// they may request new scripts or styles after the previous tree is gone.
func snapshotRequest(r *http.Request) bool {
	if r.Method != "GET" || r.URL.RawQuery != "" || r.URL.RawPath != "" || !isHTMLDocRequest(r.URL.Path) {
		return false
	}
	for _, k := range []string{"Cookie", "Authorization", "Range", "If-Range", "If-Modified-Since", "If-Unmodified-Since", "If-None-Match", "If-Match", "Upgrade", "Sec-Fetch-Dest"} {
		if r.Header.Get(k) != "" {
			return false
		}
	}
	return r.Header.Get("Accept") == "" || r.Header.Get("Accept") == "*/*"
}

func (h *DevHub) staticEditsAllowed() bool {
	s := h.snapshots.Load()
	return s != nil && s.allowed()
}

type staticSnapshot struct {
	host, path, revision string
	body                 []byte
}
type devSnapshots struct {
	mu      sync.Mutex
	recent  []staticSnapshot
	allowed func() bool
}

// Keep at most eight complete HTML responses, each no larger than 2 MiB.
// Recording happens at the static file server, never at the SSR or API layer.
type snapshotWriter struct {
	http.ResponseWriter
	buf  bytes.Buffer
	skip bool
}

func (w *snapshotWriter) WriteHeader(code int) {
	if code != 200 {
		w.skip = true
	}
	w.ResponseWriter.WriteHeader(code)
}
func (w *snapshotWriter) Write(data []byte) (int, error) {
	if w.buf.Len()+len(data) > 2<<20 {
		w.skip = true
	}
	if !w.skip {
		w.buf.Write(data)
	}
	return w.ResponseWriter.Write(data)
}
func (h *DevHub) recordStatic(next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		s := h.snapshots.Load()
		if s == nil || !snapshotRequest(r) || !s.allowed() {
			next.ServeHTTP(w, r)
			return
		}
		revision := h.documentRevision()
		writer := &snapshotWriter{ResponseWriter: w}
		next.ServeHTTP(writer, r)
		if writer.skip || writer.buf.Len() == 0 || writer.Header().Get("Content-Type") != "text/html; charset=utf-8" || writer.Header().Get("Set-Cookie") != "" || writer.Header().Get("Content-Encoding") != "" {
			return
		}
		s.mu.Lock()
		defer s.mu.Unlock()
		for i, v := range s.recent {
			if v.host == r.Host && v.path == r.URL.Path {
				s.recent = append(s.recent[:i], s.recent[i+1:]...)
				break
			}
		}
		if len(s.recent) == 8 {
			s.recent = append(s.recent[:0], s.recent[1:]...)
		}
		s.recent = append(s.recent, staticSnapshot{r.Host, r.URL.Path, revision, writer.buf.Bytes()})
	})
}
func (h *DevHub) serveSnapshot(w http.ResponseWriter, r *http.Request) bool {
	s := h.snapshots.Load()
	if s == nil || !snapshotRequest(r) || !s.allowed() {
		return false
	}
	revision := h.documentRevision()
	s.mu.Lock()
	var data []byte
	for _, v := range s.recent {
		if v.host == r.Host && v.path == r.URL.Path && v.revision == revision {
			data = v.body
			break
		}
	}
	s.mu.Unlock()
	if data == nil {
		return false
	}
	w.Header().Set("Cache-Control", "no-store")
	w.Header().Set("Content-Type", "text/html; charset=utf-8")
	w.Header().Set("X-Krate-Dev-Snapshot", "previous")
	_, _ = w.Write(data)
	return true
}
