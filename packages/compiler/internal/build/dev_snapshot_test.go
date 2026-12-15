package build

import (
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
)

func TestDevLabelPatch(t *testing.T) {
	const document = "<div id=root><button data-k=k:1>Other</button><button data-k=k:2>Add</button></div><script src=a.js></script>"
	for _, label := range []string{"A", "Subtract", "Add one", "増やす"} {
		patch := devLabelPatch([]byte(document), []byte(strings.Replace(document, "Add", label, 1)))
		if len(patch) != 1 || patch[0].Key != "k:2" || patch[0].Before != "Add" || patch[0].After != label {
			t.Fatalf("%q: %#v", label, patch)
		}
	}
	both := strings.NewReplacer("Add", "<strong>New</strong>", "Other", "Exit").Replace(document)
	if got := devLabelPatch([]byte(document), []byte(both)); len(got) != 2 || got[1].NewWrap != "strong" {
		t.Fatal(got)
	}
	for _, after := range []string{document, "", strings.Replace(document, "Add", "<i class=x>New</i>", 1), strings.Replace(document, "Add", "<!--k:4-->Add", 1), strings.NewReplacer("Add", "New", "a.js", "b.js").Replace(document)} {
		if patch := devLabelPatch([]byte(document), []byte(after)); patch != nil {
			t.Errorf("unexpected patch %#v", patch)
		}
	}
	for _, before := range []string{"<!--" + document + "-->", "<script>" + document + "</script>", "<button>Add</button>"} {
		if patch := devLabelPatch([]byte(before), []byte(strings.Replace(before, "Add", "New", 1))); patch != nil {
			t.Errorf("unexpected patch %#v", patch)
		}
	}
}

func TestDevBuildSnapshot(t *testing.T) {
	h := NewDevHub()
	allowed := true
	h.snapshots.Store(&devSnapshots{allowed: func() bool { return allowed }})
	calls := 0
	handler := devBuildGate(h, h.recordStatic(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		calls++
		w.Header().Set("Content-Type", "text/html; charset=utf-8")
		if r.URL.Path == "/private/" {
			w.Header().Set("Set-Cookie", "session=abc")
		}
		_, _ = w.Write([]byte("complete"))
	})))
	req := httptest.NewRequest("GET", "/article/", nil)
	handler.ServeHTTP(httptest.NewRecorder(), req)
	private := httptest.NewRequest("GET", "/private/", nil)
	handler.ServeHTTP(httptest.NewRecorder(), private)
	h.BeginBuild()
	defer h.EndBuild()
	rec := httptest.NewRecorder()
	handler.ServeHTTP(rec, req)
	if calls != 2 || rec.Body.String() != "complete" || rec.Header().Get("Cache-Control") != "no-store" {
		t.Fatalf("snapshot missing %d %#v", calls, rec)
	}
	miss := func(r *http.Request) {
		t.Helper()
		if h.serveSnapshot(httptest.NewRecorder(), r) {
			t.Errorf("unexpected snapshot for %v", r)
		}
	}
	miss(private)
	miss(httptest.NewRequest("GET", "/article/?x=1", nil))
	miss(httptest.NewRequest("POST", "/article/", nil))
	miss(httptest.NewRequest("GET", "http://other.test/article/", nil))
	for _, k := range []string{"Cookie", "Authorization", "Sec-Fetch-Dest", "If-None-Match", "Range", "Accept"} {
		r := httptest.NewRequest("GET", "/article/", nil)
		r.Header.Set(k, "test")
		miss(r)
	}
	allowed = false
	miss(req)
	allowed = true
	h.Publish(DevEvent{Type: "reload"})
	miss(req)
}
