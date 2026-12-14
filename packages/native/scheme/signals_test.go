package scheme

import (
	"context"
	"io"
	"net/http"
	"net/http/httptest"
	"testing"
	"testing/synctest"
	"time"

	"github.com/kratejs/krate/packages/native/krate"
	"github.com/kratejs/krate/packages/native/wire"
)

func getSignals(t testing.TB, ts *httptest.Server, names string) *http.Response {
	t.Helper()
	resp, err := http.Get(ts.URL + "/__krate/signals?names=" + names)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { resp.Body.Close() })
	return resp
}

type sigFrame struct {
	Name string
	Int  int64
	Str  string
	Err  *errInfo
}

// readSig reads one {"sig":..,"v"|"err":..} frame; values are int or string.
func readSig(t testing.TB, r io.Reader) sigFrame {
	t.Helper()
	d := next(t, r)
	var f sigFrame
	if err := d.BeginObject(); err != nil {
		t.Fatal(err)
	}
	for d.More() {
		k, _ := d.Key()
		var err error
		switch k {
		case "sig":
			f.Name, err = d.String()
		case "v":
			switch d.Kind() {
			case wire.KindString:
				f.Str, err = d.String()
			default:
				f.Int, err = d.Int()
			}
		case "err":
			f.Err = parseErr(t, d)
		default:
			t.Fatalf("key %q", k)
		}
		if err != nil {
			t.Fatal(err)
		}
	}
	if err := d.EndObject(); err != nil {
		t.Fatal(err)
	}
	return f
}

func intSignal(reg *Registry, name string, s *krate.Signal[int64]) {
	reg.Signal(name, SignalOf(s, func(e *wire.Encoder, v int64) { e.Int(v) }))
}

type bufferedSignals struct{ *httptest.ResponseRecorder }

func (bufferedSignals) WaitSignalFlush(context.Context) time.Duration { return time.Second }

func TestSignalFlushAfterBurst(t *testing.T) {
	synctest.Test(t, func(t *testing.T) {
		reg := NewRegistry()
		level := krate.NewSignal(int64(1))
		intSignal(reg, "m.Level", level)
		ctx, cancel := context.WithCancel(context.Background())
		defer cancel()
		req := httptest.NewRequestWithContext(ctx, http.MethodGet, "/__krate/signals?names=m.Level", nil)
		w := bufferedSignals{httptest.NewRecorder()}
		go New(Options{Registry: reg}).ServeHTTP(w, req)
		synctest.Wait()
		// The burst lasts longer than the delay, but each gap is shorter.
		for _, v := range []int64{2, 3} {
			time.Sleep(750 * time.Millisecond)
			level.Set(v)
			synctest.Wait()
		}
		time.Sleep(10 * time.Second)
		synctest.Wait()
		level.Set(4)
		synctest.Wait()
		cancel()
		synctest.Wait()
		time.Sleep(10 * time.Second)
		for want := int64(1); want <= 3; want++ {
			if f := readSig(t, w.Body); f.Name != "m.Level" || f.Int != want {
				t.Fatalf("want %d, got %+v", want, f)
			}
		}
		d := next(t, w.Body)
		if d.BeginObject() != nil || d.More() || d.EndObject() != nil {
			t.Fatal("missing empty frame after the burst")
		}
		if f := readSig(t, w.Body); f.Int != 4 || w.Body.Len() != 0 {
			t.Fatalf("expected only the final update before cancellation, got %+v and %d more bytes", f, w.Body.Len())
		}
	})
}

func TestSignalsInitialAndChanges(t *testing.T) {
	reg := NewRegistry()
	count := krate.NewSignal(int64(1))
	title := krate.NewSignal("hello")
	intSignal(reg, "m.Count", count)
	reg.Signal("m.Title", SignalOf(title, func(e *wire.Encoder, v string) { e.String(v) }))
	_, ts := newTestServer(t, Options{Registry: reg})

	resp := getSignals(t, ts, "m.Count,m.Missing,m.Title")
	if resp.Header.Get("Content-Type") != "application/x-krate-frames" {
		t.Fatal(resp.Header.Get("Content-Type"))
	}
	// The unknown name is answered before any values arrive.
	f := readSig(t, resp.Body)
	if f.Name != "m.Missing" || f.Err == nil || f.Err.Code != "not_found" {
		t.Fatalf("%+v", f)
	}
	got := map[string]sigFrame{}
	for range 2 {
		f := readSig(t, resp.Body)
		got[f.Name] = f
	}
	if got["m.Count"].Int != 1 || got["m.Title"].Str != "hello" {
		t.Fatalf("initial values: %+v", got)
	}

	count.Set(2)
	if f := readSig(t, resp.Body); f.Name != "m.Count" || f.Int != 2 {
		t.Fatalf("%+v", f)
	}
	title.Set("bye")
	if f := readSig(t, resp.Body); f.Name != "m.Title" || f.Str != "bye" {
		t.Fatalf("%+v", f)
	}
}
