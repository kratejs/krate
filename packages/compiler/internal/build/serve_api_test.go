package build

import (
	"io"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"testing"

	"github.com/kratejs/krate/packages/native/jsruntime"
)

func newGate(t *testing.T, code string, dev bool) *middlewareGate {
	t.Helper()
	p := filepath.Join(t.TempDir(), "middleware.js")
	if err := os.WriteFile(p, []byte(code), 0o644); err != nil {
		t.Fatal(err)
	}
	rt, err := jsruntime.NewMiddlewareRuntime(p)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(rt.Close)
	return &middlewareGate{rt: rt, dev: dev, file: p}
}

func TestForwardedHeadersMiddlewareStripsSpoofing(t *testing.T) {
	t.Parallel()
	var got http.Header
	capture := http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) { got = r.Header.Clone() })
	r := httptest.NewRequest("GET", "http://svc/", nil)
	r.RemoteAddr = "203.0.113.7:4000"
	r.Header.Set("X-Forwarded-For", "1.2.3.4")
	r.Header.Set("X-Real-IP", "1.2.3.4")
	forwardedHeadersMiddleware(false, 0, capture).ServeHTTP(httptest.NewRecorder(), r)
	if got.Get("X-Forwarded-For") != "203.0.113.7" || got.Get("X-Real-IP") != "" {
		t.Errorf("untrusted: XFF=%q X-Real-IP=%q", got.Get("X-Forwarded-For"), got.Get("X-Real-IP"))
	}
	r = httptest.NewRequest("GET", "http://svc/", nil)
	r.RemoteAddr = "10.0.0.9:4000"
	r.Header.Set("X-Forwarded-For", "1.2.3.4")
	forwardedHeadersMiddleware(true, 0, capture).ServeHTTP(httptest.NewRecorder(), r)
	if got.Get("X-Forwarded-For") != "1.2.3.4, 10.0.0.9" {
		t.Errorf("trusted: XFF=%q", got.Get("X-Forwarded-For"))
	}
}

// A matcher-less middleware must not be skipped just because the URL ends in a
// static extension: API routes and missing files still go through it.
func TestMiddlewareGateStaticExtensionBypass(t *testing.T) {
	t.Parallel()
	next := http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) { _, _ = io.WriteString(w, "secret") })
	g := newGate(t, `export function middleware(request) { return new Response("denied", { status: 401 }); }`, false)
	g.staticExists = func(p string) bool { return p == "/real.pdf" }
	h := g.wrap(next)
	do := func(path string) int {
		rec := httptest.NewRecorder()
		h.ServeHTTP(rec, httptest.NewRequest("GET", "http://example.com"+path, nil))
		return rec.Code
	}
	for _, p := range []string{"/api/files/report.pdf", "/api/files/a.txt", "/api/x.js", "/__krate/action/id.css", "/missing.pdf"} {
		if code := do(p); code != 401 {
			t.Errorf("%s: middleware skipped (status %d), want 401", p, code)
		}
	}
	if code := do("/real.pdf"); code != 200 {
		t.Errorf("real static file should skip middleware, got %d", code)
	}
	g.staticExists = nil
	if code := do("/real.pdf"); code != 401 {
		t.Errorf("with no static layer middleware must always run, got %d", code)
	}
}

func TestMiddlewareCompletionValueIsDiscarded(t *testing.T) {
	t.Parallel()
	g := newGate(t, `
export function middleware(request) {
  return new Response("teapot", { status: 418 });
}
123456789012345678901234567890n;
`, false)
	h := g.wrap(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) { _, _ = io.WriteString(w, "page") }))
	rec := httptest.NewRecorder()
	h.ServeHTTP(rec, httptest.NewRequest("GET", "http://example.com/x", nil))
	if rec.Code != 418 {
		t.Fatalf("a trailing BigInt expression must not break loading the middleware: %d %q", rec.Code, rec.Body)
	}
}

// NextResponse.next() with cookies.set() carries x-middleware-set-cookie: the
// client must not see it, and the forwarded request must carry the cookie.
func TestMiddlewareSetCookieJoinsRequestCookies(t *testing.T) {
	t.Parallel()
	g := newGate(t, `
export function middleware(request) {
  const line = "theme=dark; Path=/; SameSite=lax";
  const gone = "old=; Path=/; Expires=Thu, 01 Jan 1970 00:00:00 GMT";
  return new Response(null, { headers: [
    ["x-middleware-next", "1"],
    ["set-cookie", line],
    ["x-middleware-set-cookie", line + "," + gone],
    ["x-middleware-custom", "internal"],
    ["x-visible", "yes"],
  ] });
}
`, false)
	var cookie string
	h := g.wrap(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		cookie = r.Header.Get("Cookie")
		_, _ = io.WriteString(w, "page")
	}))
	rec := httptest.NewRecorder()
	req := httptest.NewRequest("GET", "http://example.com/x", nil)
	req.Header.Set("Cookie", "keep=1; theme=light; old=2")
	h.ServeHTTP(rec, req)
	if cookie != "keep=1; theme=dark" {
		t.Errorf("forwarded Cookie = %q, want keep=1; theme=dark", cookie)
	}
	for name := range rec.Header() {
		if isMiddlewareProtocolHeader(name) {
			t.Errorf("client response leaks %s", name)
		}
	}
	if rec.Header().Get("Set-Cookie") != "theme=dark; Path=/; SameSite=lax" || rec.Header().Get("X-Visible") != "yes" {
		t.Errorf("response headers = %v", rec.Header())
	}

	g = newGate(t, `
export function middleware(request) {
  return new Response("no", { status: 403, headers: { "x-middleware-set-cookie": "a=1", "x-ok": "1" } });
}
`, false)
	rec = httptest.NewRecorder()
	g.wrap(http.NotFoundHandler()).ServeHTTP(rec, httptest.NewRequest("GET", "http://example.com/x", nil))
	if rec.Code != 403 || rec.Header().Get("X-Middleware-Set-Cookie") != "" || rec.Header().Get("X-Ok") != "1" {
		t.Errorf("response: %d %v", rec.Code, rec.Header())
	}
}

func TestSplitSetCookieList(t *testing.T) {
	t.Parallel()
	got := splitSetCookieList("a=1; Expires=Thu, 01 Jan 1970 00:00:00 GMT, b=2; Path=/,c=3")
	want := []string{"a=1; Expires=Thu, 01 Jan 1970 00:00:00 GMT", "b=2; Path=/", "c=3"}
	if len(got) != len(want) {
		t.Fatalf("got %q", got)
	}
	for i := range want {
		if got[i] != want[i] {
			t.Errorf("[%d] = %q, want %q", i, got[i], want[i])
		}
	}
}

// A matcher copied from Next excludes _next/static, not Krate's output, so the
// gate itself keeps middleware off build assets.
func TestMiddlewareSkipsBuildAssets(t *testing.T) {
	t.Parallel()
	g := newGate(t, `
export function middleware(request) { return Response.redirect(new URL("/login", request.url), 307); }
export const config = { matcher: ["/((?!api|_next/static|_next/image|favicon.ico).*)"] };
`, false)
	g.staticExists = func(p string) bool {
		return p == "/chunks/runtime.abc123.js" || p == "/styles.abc123.css" || p == "/assets/report.pdf"
	}
	g.buildAsset = func(p string) bool {
		return (p == "/styles.abc123.css" || isFrameworkOutputURL(p)) && g.staticExists(p)
	}
	h := g.wrap(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) { _, _ = io.WriteString(w, "file") }))
	for path, want := range map[string]int{"/chunks/runtime.abc123.js": 200, "/styles.abc123.css": 200, "/chunks/missing.js": 307, "/assets/report.pdf": 307, "/dashboard": 307} {
		rec := httptest.NewRecorder()
		h.ServeHTTP(rec, httptest.NewRequest("GET", "http://example.com"+path, nil))
		if rec.Code != want {
			t.Errorf("%s: status %d, want %d", path, rec.Code, want)
		}
	}
}

// Next posts a server action to the page URL, so middleware sees the page path.
// Krate posts to /__krate/action/<id>; middleware is shown the page it came from.
func TestMiddlewareSeesActionPagePath(t *testing.T) {
	t.Parallel()
	g := newGate(t, `
export function middleware(request) {
  const u = new URL(request.url);
  if (u.pathname.startsWith("/dashboard")) return new Response("seen " + u.pathname + u.search, { status: 401 });
  return new Response(null, { headers: { "x-middleware-rewrite": "/elsewhere" } });
}
export const config = { matcher: ["/dashboard/:path*", "/login"] };
`, false)
	g.basePath = "/app"
	var ran string
	h := g.wrap(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) { ran = r.URL.Path }))
	post := func(set func(r *http.Request)) *httptest.ResponseRecorder {
		rec := httptest.NewRecorder()
		r := httptest.NewRequest("POST", "http://example.com/__krate/action/abc", nil)
		set(r)
		h.ServeHTTP(rec, r)
		return rec
	}
	rec := post(func(r *http.Request) { r.Header.Set("X-Krate-Return", "/app/dashboard/invoices?page=2") })
	if rec.Code != 401 || rec.Body.String() != "seen /dashboard/invoices?page=2" {
		t.Errorf("X-Krate-Return: %d %q", rec.Code, rec.Body)
	}
	rec = post(func(r *http.Request) { r.Header.Set("Referer", "http://example.com/app/dashboard") })
	if rec.Code != 401 {
		t.Errorf("Referer: %d %q", rec.Code, rec.Body)
	}
	ran = ""
	rec = post(func(r *http.Request) { r.Header.Set("Referer", "https://evil.example/app/dashboard") })
	if rec.Code != 200 || ran != "/__krate/action/abc" {
		t.Errorf("cross-origin Referer must not pick the page: %d %q ran=%q", rec.Code, rec.Body, ran)
	}
	ran = ""
	rec = post(func(r *http.Request) { r.Header.Set("X-Krate-Return", "/app/login") })
	if rec.Code != 200 || ran != "/__krate/action/abc" {
		t.Errorf("a page rewrite must not move the action: %d ran=%q", rec.Code, ran)
	}
}

// A locale-prefix middleware redirects any path without a locale. When an
// action POST names no page, that redirect would point at a URL that cannot
// take the POST, so it is refused with a clear status instead.
func TestMiddlewareActionWithoutPageDoesNotRedirect(t *testing.T) {
	t.Parallel()
	g := newGate(t, `
export function middleware(request) {
  const u = new URL(request.url);
  if (!/^\/en(\/|$)/.test(u.pathname)) return Response.redirect(new URL("/en" + u.pathname, u), 307);
}
export const config = { matcher: "/((?!api|_next|.*\\..*).*)" };
`, false)
	h := g.wrap(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) { w.WriteHeader(204) }))
	post := func(path string, set func(r *http.Request)) *httptest.ResponseRecorder {
		rec := httptest.NewRecorder()
		r := httptest.NewRequest("POST", "http://example.com"+path, nil)
		set(r)
		h.ServeHTTP(rec, r)
		return rec
	}
	rec := post("/__krate/action/abc", func(r *http.Request) {})
	if rec.Code != 400 || rec.Header().Get("Location") != "" {
		t.Errorf("no page: %d Location=%q", rec.Code, rec.Header().Get("Location"))
	}
	rec = post("/__krate/action/abc", func(r *http.Request) { r.Header.Set("X-Krate-Return", "/en/contact") })
	if rec.Code != 204 {
		t.Errorf("with page: %d", rec.Code)
	}
	rec = post("/contact", func(r *http.Request) {})
	if rec.Code != 307 {
		t.Errorf("ordinary POST keeps its redirect: %d", rec.Code)
	}
}
