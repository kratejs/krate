package icons

import (
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"sync/atomic"
	"testing"
	"time"
)

const testSVG = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M1 2h3"/></svg>`

// fakeAPI is an Iconify API stand-in: reply decides the answer to each
// request from its number (1-based). The fetcher built on it never sleeps: a
// wait is recorded in slept and moves its clock forward.
type fakeAPI struct {
	t       *testing.T
	served  atomic.Int64
	slept   []time.Duration
	clock   time.Time
	fetcher *iconFetcher
}

// requests is how many requests the API has answered.
func (a *fakeAPI) requests() int { return int(a.served.Load()) }

// testClockStart is where every fake API's clock starts.
var testClockStart = time.Date(2026, 12, 8, 12, 0, 0, 0, time.UTC)

func newFakeAPI(t *testing.T, random float64, reply func(n int, w http.ResponseWriter)) *fakeAPI {
	t.Helper()
	api := &fakeAPI{t: t, clock: testClockStart}
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		reply(int(api.served.Add(1)), w)
	}))
	t.Cleanup(srv.Close)
	api.fetcher = &iconFetcher{
		baseURL: srv.URL,
		client:  srv.Client(),
		sleep: func(d time.Duration) {
			api.slept = append(api.slept, d)
			api.clock = api.clock.Add(d)
		},
		now:    func() time.Time { return api.clock },
		random: func() float64 { return random },
	}
	return api
}

// useAsIconAPI routes ResolveIcon to the fake for the rest of the test.
func (a *fakeAPI) useAsIconAPI() {
	prev := iconAPI
	iconAPI = a.fetcher
	a.t.Cleanup(func() { iconAPI = prev })
}

func status(code int, headers ...string) func(w http.ResponseWriter) {
	return func(w http.ResponseWriter) {
		for i := 0; i+1 < len(headers); i += 2 {
			w.Header().Set(headers[i], headers[i+1])
		}
		w.WriteHeader(code)
	}
}

func okSVG(w http.ResponseWriter) { _, _ = w.Write([]byte(testSVG)) }

func TestFetchRetriesRateLimitThenSucceeds(t *testing.T) {
	api := newFakeAPI(t, 0, func(n int, w http.ResponseWriter) {
		if n <= 2 {
			status(http.StatusTooManyRequests)(w)
			return
		}
		okSVG(w)
	})
	body, err := api.fetcher.fetch("lucide", "home")
	if err != nil {
		t.Fatalf("fetch: %v", err)
	}
	if string(body) != testSVG {
		t.Errorf("body = %q", body)
	}
	if api.requests() != 3 {
		t.Errorf("requests = %d, want 3", api.requests())
	}
	if len(api.slept) != 2 {
		t.Errorf("slept %v, want two waits", api.slept)
	}
}

func TestFetchRetriesServerErrorsAndNetworkErrors(t *testing.T) {
	for _, code := range []int{500, 502, 503, 504} {
		api := newFakeAPI(t, 0, func(n int, w http.ResponseWriter) {
			if n == 1 {
				status(code)(w)
				return
			}
			okSVG(w)
		})
		if _, err := api.fetcher.fetch("lucide", "home"); err != nil {
			t.Errorf("status %d: fetch: %v", code, err)
		}
		if api.requests() != 2 {
			t.Errorf("status %d: requests = %d, want 2", code, api.requests())
		}
	}

	// A connection the server drops is a network error on the client.
	api := newFakeAPI(t, 0, func(n int, w http.ResponseWriter) {
		if n == 1 {
			conn, _, err := w.(http.Hijacker).Hijack()
			if err == nil {
				conn.Close()
			}
			return
		}
		okSVG(w)
	})
	if _, err := api.fetcher.fetch("lucide", "home"); err != nil {
		t.Errorf("dropped connection: fetch: %v", err)
	}
	if api.requests() != 2 {
		t.Errorf("dropped connection: requests = %d, want 2", api.requests())
	}
}

// The wait doubles on every retry up to the cap, and the jitter takes off at
// most half of it.
func TestFetchBackoffIsExponentialWithJitter(t *testing.T) {
	always429 := func(n int, w http.ResponseWriter) { status(http.StatusTooManyRequests)(w) }
	ms := func(v ...int) []time.Duration {
		out := make([]time.Duration, len(v))
		for i, x := range v {
			out[i] = time.Duration(x) * time.Millisecond
		}
		return out
	}
	for _, tc := range []struct {
		name   string
		random float64
		want   []time.Duration
	}{
		{"least jitter", 0, ms(250, 500, 1000, 2000, 4000)},
		{"mid jitter", 0.5, ms(375, 750, 1500, 3000, 6000)},
		{"most jitter", 1, ms(500, 1000, 2000, 4000, 8000)},
	} {
		api := newFakeAPI(t, tc.random, always429)
		if _, err := api.fetcher.fetch("lucide", "home"); err == nil {
			t.Fatalf("%s: fetch succeeded against an API that always answers 429", tc.name)
		}
		if len(api.slept) != len(tc.want) {
			t.Fatalf("%s: slept %v, want %v", tc.name, api.slept, tc.want)
		}
		for i := range tc.want {
			if api.slept[i] != tc.want[i] {
				t.Errorf("%s: wait %d = %s, want %s", tc.name, i+1, api.slept[i], tc.want[i])
			}
		}
	}

	// The cap holds however many retries came before.
	f := &iconFetcher{random: func() float64 { return 1 }}
	if got := f.retryDelay(40, 0); got != iconBackoffMax {
		t.Errorf("retryDelay(40) = %s, want the cap %s", got, iconBackoffMax)
	}
}

func TestFetchHonoursRetryAfter(t *testing.T) {
	// Seconds: the wait is never shorter than asked, the jitter adds to it.
	for _, tc := range []struct {
		random float64
		want   time.Duration
	}{
		{0, 7 * time.Second},
		{1, 7*time.Second + 250*time.Millisecond},
	} {
		api := newFakeAPI(t, tc.random, func(n int, w http.ResponseWriter) {
			if n == 1 {
				status(http.StatusTooManyRequests, "Retry-After", "7")(w)
				return
			}
			okSVG(w)
		})
		if _, err := api.fetcher.fetch("lucide", "home"); err != nil {
			t.Fatalf("fetch: %v", err)
		}
		if len(api.slept) != 1 || api.slept[0] != tc.want {
			t.Errorf("random %v: slept %v, want [%s]", tc.random, api.slept, tc.want)
		}
	}

	// An HTTP date, on a 503.
	at := testClockStart.Add(12 * time.Second).Format(http.TimeFormat)
	api := newFakeAPI(t, 0, func(n int, w http.ResponseWriter) {
		if n == 1 {
			status(http.StatusServiceUnavailable, "Retry-After", at)(w)
			return
		}
		okSVG(w)
	})
	if _, err := api.fetcher.fetch("lucide", "home"); err != nil {
		t.Fatalf("fetch: %v", err)
	}
	if len(api.slept) != 1 || api.slept[0] != 12*time.Second {
		t.Errorf("slept %v, want [12s]", api.slept)
	}
}

func TestParseRetryAfter(t *testing.T) {
	now := time.Date(2026, 12, 8, 12, 0, 0, 0, time.UTC)
	for _, tc := range []struct {
		in   string
		want time.Duration
	}{
		{"", 0},
		{"3", 3 * time.Second},
		{" 10 ", 10 * time.Second},
		{"0", 0},
		{"-5", 0},
		{"soon", 0},
		{"99999999999", 24 * time.Hour},
		{now.Add(90 * time.Second).Format(http.TimeFormat), 90 * time.Second},
		{now.Add(-time.Minute).Format(http.TimeFormat), 0},
	} {
		if got := parseRetryAfter(tc.in, now); got != tc.want {
			t.Errorf("parseRetryAfter(%q) = %s, want %s", tc.in, got, tc.want)
		}
	}
}

// When the retries run out the build still fails, with what the API answered
// and how long it was given.
func TestFetchFailsClearlyWhenRetriesRunOut(t *testing.T) {
	api := newFakeAPI(t, 1, func(n int, w http.ResponseWriter) { status(http.StatusTooManyRequests)(w) })
	_, err := api.fetcher.fetch("lucide", "home")
	if err == nil {
		t.Fatal("fetch succeeded against an API that always answers 429")
	}
	if api.requests() != iconFetchAttempts {
		t.Errorf("requests = %d, want %d", api.requests(), iconFetchAttempts)
	}
	for _, want := range []string{"rate limiting", "429", "gave up after 6 attempts over 15.5s"} {
		if !strings.Contains(err.Error(), want) {
			t.Errorf("error %q does not mention %q", err, want)
		}
	}

	api = newFakeAPI(t, 0, func(n int, w http.ResponseWriter) { status(http.StatusBadGateway)(w) })
	_, err = api.fetcher.fetch("lucide", "home")
	if err == nil || !strings.Contains(err.Error(), "api returned status 502") || !strings.Contains(err.Error(), "gave up after 6 attempts") {
		t.Errorf("error = %v, want the 502 and the attempts", err)
	}
}

// A Retry-After longer than the build waits ends the retries at once: the
// error names the wait instead of the build sleeping through it.
func TestFetchGivesUpOnLongRetryAfter(t *testing.T) {
	api := newFakeAPI(t, 0, func(n int, w http.ResponseWriter) {
		status(http.StatusTooManyRequests, "Retry-After", "3600")(w)
	})
	_, err := api.fetcher.fetch("lucide", "home")
	if err == nil {
		t.Fatal("fetch succeeded")
	}
	if api.requests() != 1 || len(api.slept) != 0 {
		t.Errorf("requests = %d, slept %v; want one request and no wait", api.requests(), api.slept)
	}
	if !strings.Contains(err.Error(), "the API asked to wait 1h0m0s") {
		t.Errorf("error %q does not name the wait", err)
	}

	// A wait that fits is taken, and counts against the budget.
	api = newFakeAPI(t, 0, func(n int, w http.ResponseWriter) {
		status(http.StatusTooManyRequests, "Retry-After", "25")(w)
	})
	_, err = api.fetcher.fetch("lucide", "home")
	if err == nil {
		t.Fatal("fetch succeeded")
	}
	var total time.Duration
	for _, d := range api.slept {
		total += d
	}
	if api.requests() != 3 || total != 50*time.Second {
		t.Errorf("requests = %d, waited %s; want 3 requests and 50s", api.requests(), total)
	}
}

// After one icon runs out of retries the next ones fail at once for a while,
// so a rate limited build does not retry every icon of every page in turn.
func TestFetchStopsAskingDuringAnOutage(t *testing.T) {
	var down atomic.Bool
	down.Store(true)
	api := newFakeAPI(t, 0, func(n int, w http.ResponseWriter) {
		if down.Load() {
			status(http.StatusTooManyRequests)(w)
			return
		}
		okSVG(w)
	})
	if _, err := api.fetcher.fetch("lucide", "home"); err == nil {
		t.Fatal("fetch succeeded")
	}
	before, waits := api.requests(), len(api.slept)

	_, err := api.fetcher.fetch("lucide", "menu")
	if err == nil {
		t.Fatal("fetch during the outage succeeded")
	}
	if api.requests() != before || len(api.slept) != waits {
		t.Errorf("a fetch during the outage made %d requests and %d waits", api.requests()-before, len(api.slept)-waits)
	}
	for _, want := range []string{"429", "no request made for lucide:menu"} {
		if !strings.Contains(err.Error(), want) {
			t.Errorf("error %q does not mention %q", err, want)
		}
	}

	// Once the cooldown has passed the API is asked again.
	down.Store(false)
	api.clock = api.clock.Add(iconOutageCooldown)
	if _, err := api.fetcher.fetch("lucide", "menu"); err != nil {
		t.Fatalf("fetch after the cooldown: %v", err)
	}
	if api.requests() != before+1 {
		t.Errorf("requests after the cooldown = %d, want %d", api.requests(), before+1)
	}
}

// A missing icon or another client error is final: no retry, no outage.
func TestFetchDoesNotRetryClientErrors(t *testing.T) {
	for code, want := range map[int]string{
		http.StatusNotFound:  "icon lucide:nope not found in registry",
		http.StatusForbidden: "api returned status 403",
	} {
		api := newFakeAPI(t, 0, func(n int, w http.ResponseWriter) { status(code)(w) })
		_, err := api.fetcher.fetch("lucide", "nope")
		if err == nil || err.Error() != want {
			t.Errorf("status %d: error = %v, want %q", code, err, want)
		}
		if api.requests() != 1 || len(api.slept) != 0 {
			t.Errorf("status %d: requests = %d, slept %v; want one request and no wait", code, api.requests(), api.slept)
		}
		if api.fetcher.outageErr != nil {
			t.Errorf("status %d started an outage", code)
		}
	}
}

func TestResolveRemoteIconRetriesAndCaches(t *testing.T) {
	t.Setenv(SharedCacheEnv, "")
	api := newFakeAPI(t, 0, func(n int, w http.ResponseWriter) {
		if n == 1 {
			status(http.StatusTooManyRequests, "Retry-After", "1")(w)
			return
		}
		okSVG(w)
	})
	api.useAsIconAPI()

	root := t.TempDir()
	for range 2 {
		ic, err := ResolveIcon(root, "lucide:home")
		if err != nil {
			t.Fatalf("ResolveIcon: %v", err)
		}
		if !strings.Contains(ic.Inner, `<path d="M1 2h3" />`) {
			t.Errorf("inner = %q", ic.Inner)
		}
	}
	if api.requests() != 2 {
		t.Errorf("requests = %d, want 2 (one 429, one fetch, then the cache)", api.requests())
	}
	dir := filepath.Join(root, ".krate", "cache", "icons", "lucide")
	entries, err := os.ReadDir(dir)
	if err != nil {
		t.Fatal(err)
	}
	if len(entries) != 1 || entries[0].Name() != "home.svg" {
		t.Errorf("cache directory holds %v, want only home.svg", entries)
	}
}

// With KRATE_ICON_CACHE_DIR a second project gets the icon without a request,
// and still ends up with its own copy.
func TestResolveRemoteIconSharedCache(t *testing.T) {
	shared := t.TempDir()
	t.Setenv(SharedCacheEnv, shared)
	api := newFakeAPI(t, 0, func(n int, w http.ResponseWriter) { okSVG(w) })
	api.useAsIconAPI()

	first, second := t.TempDir(), t.TempDir()
	if _, err := ResolveIcon(first, "lucide:home"); err != nil {
		t.Fatalf("first project: %v", err)
	}
	if got, err := os.ReadFile(filepath.Join(shared, "lucide", "home.svg")); err != nil || string(got) != testSVG {
		t.Fatalf("shared cache entry = %q, %v", got, err)
	}

	ic, err := ResolveIcon(second, "lucide:home")
	if err != nil {
		t.Fatalf("second project: %v", err)
	}
	if !strings.Contains(ic.Inner, `<path d="M1 2h3" />`) {
		t.Errorf("inner = %q", ic.Inner)
	}
	if api.requests() != 1 {
		t.Errorf("requests = %d, want 1: the second project reads the shared cache", api.requests())
	}
	if got, err := os.ReadFile(filepath.Join(second, ".krate", "cache", "icons", "lucide", "home.svg")); err != nil || string(got) != testSVG {
		t.Errorf("second project's own cache entry = %q, %v", got, err)
	}

	// A damaged shared entry is dropped and fetched again, not used.
	if err := os.WriteFile(filepath.Join(shared, "lucide", "home.svg"), []byte("not an icon"), 0644); err != nil {
		t.Fatal(err)
	}
	if _, err := ResolveIcon(t.TempDir(), "lucide:home"); err != nil {
		t.Fatalf("third project: %v", err)
	}
	if api.requests() != 2 {
		t.Errorf("requests = %d, want 2 after the shared entry was damaged", api.requests())
	}
}

// An icon the API cannot serve fails the build even with a shared cache set.
func TestResolveRemoteIconFailureIsNotCached(t *testing.T) {
	shared := t.TempDir()
	t.Setenv(SharedCacheEnv, shared)
	api := newFakeAPI(t, 0, func(n int, w http.ResponseWriter) { status(http.StatusTooManyRequests)(w) })
	api.useAsIconAPI()

	root := t.TempDir()
	_, err := ResolveIcon(root, "lucide:home")
	if err == nil || !strings.Contains(err.Error(), "429") {
		t.Fatalf("error = %v, want the 429", err)
	}
	for _, dir := range []string{shared, filepath.Join(root, ".krate")} {
		_ = filepath.WalkDir(dir, func(path string, d os.DirEntry, err error) error {
			if err == nil && !d.IsDir() {
				t.Errorf("a failed fetch left %s behind", path)
			}
			return nil
		})
	}
	if api.requests() != iconFetchAttempts {
		t.Errorf("requests = %d, want %d", api.requests(), iconFetchAttempts)
	}
}
