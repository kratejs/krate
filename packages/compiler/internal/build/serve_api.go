package build

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/http/httputil"
	"net/url"
	"os"
	"path"
	"strings"
	"sync/atomic"
	"time"

	"github.com/kratejs/krate/packages/native/jsruntime"
)

// proxySettings are server.trustProxy and server.trustedProxies of the server
// a request reached. Without trust the server ignores client-supplied
// X-Forwarded-* headers; with it it honors them (request URLs, CSRF origin
// check, client IP), and hops is how many proxies sit in front of the server.
// forwardedHeadersMiddleware attaches them to the request context, so servers
// in one process each keep their own.
type proxySettings struct {
	trust bool
	hops  int
}

type proxySettingsKey struct{}

// proxyOf returns the proxy settings of the server r reached; a request that
// did not pass forwardedHeadersMiddleware is untrusted.
func proxyOf(r *http.Request) proxySettings {
	p, _ := r.Context().Value(proxySettingsKey{}).(proxySettings)
	return p
}

// firstForwarded returns the first element of a comma-separated forwarded
// header value.
func firstForwarded(v string) string {
	if i := strings.IndexByte(v, ','); i >= 0 {
		v = v[:i]
	}
	return strings.TrimSpace(v)
}

// requestHost is the host the client addressed: the Host header, or
// X-Forwarded-Host behind a trusted proxy.
func requestHost(r *http.Request) string {
	if proxyOf(r).trust {
		if h := firstForwarded(r.Header.Get("X-Forwarded-Host")); h != "" {
			return h
		}
	}
	return r.Host
}

// requestScheme is "https" for TLS connections (or a trusted
// X-Forwarded-Proto), else "http".
func requestScheme(r *http.Request) string {
	if proxyOf(r).trust {
		switch p := strings.ToLower(firstForwarded(r.Header.Get("X-Forwarded-Proto"))); p {
		case "http", "https":
			return p
		}
	}
	if r.TLS != nil {
		return "https"
	}
	return "http"
}

// requestBaseURL builds scheme://host for the request as the client saw it.
func requestBaseURL(r *http.Request) string {
	return requestScheme(r) + "://" + requestHost(r)
}

// requestFullURL is the absolute URL handed to JS handlers and middleware.
func requestFullURL(r *http.Request) string {
	return requestBaseURL(r) + r.URL.RequestURI()
}

// clientIP is the peer address, or behind a trusted proxy the X-Forwarded-For
// entry that trustedProxies hops (default 1) from the right. The leftmost entry
// is whatever the client sent, so it never decides the address.
// forwardedHeadersMiddleware has already appended the peer as the last entry.
func clientIP(r *http.Request) string {
	if p := proxyOf(r); p.trust {
		var chain []string
		for _, part := range strings.Split(r.Header.Get("X-Forwarded-For"), ",") {
			if part = strings.TrimSpace(part); part != "" {
				chain = append(chain, part)
			}
		}
		if n := len(chain); n > 0 {
			hops := p.hops
			if hops < 1 {
				hops = 1
			}
			i := n - 1 - hops
			if i < 0 {
				i = 0
			}
			return chain[i]
		}
	}
	host, _, err := net.SplitHostPort(r.RemoteAddr)
	if err != nil {
		return r.RemoteAddr
	}
	return host
}

// forwardedHeadersMiddleware makes X-Forwarded-* reliable for everything
// downstream (JS handlers, sidecars, migrated code reading x-forwarded-for).
// Without a trusted proxy the client-supplied values are replaced by what the
// server observed; with one, the observed peer is appended to the chain.
func forwardedHeadersMiddleware(trust bool, hops int, next http.Handler) http.Handler {
	settings := proxySettings{trust: trust, hops: hops}
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		r = r.WithContext(context.WithValue(r.Context(), proxySettingsKey{}, settings))
		peer, _, err := net.SplitHostPort(r.RemoteAddr)
		if err != nil {
			peer = r.RemoteAddr
		}
		if !trust {
			r.Header.Del("Forwarded")
			r.Header.Del("X-Real-Ip")
			r.Header.Set("X-Forwarded-For", peer)
			r.Header.Set("X-Forwarded-Host", r.Host)
			if r.TLS != nil {
				r.Header.Set("X-Forwarded-Proto", "https")
			} else {
				r.Header.Set("X-Forwarded-Proto", "http")
			}
		} else if peer != "" {
			if prior := r.Header.Get("X-Forwarded-For"); prior != "" {
				r.Header.Set("X-Forwarded-For", prior+", "+peer)
			} else {
				r.Header.Set("X-Forwarded-For", peer)
			}
		}
		next.ServeHTTP(w, r)
	})
}

// forwardedNames are the headers forwardedHeadersMiddleware writes.
var forwardedNames = []string{"X-Forwarded-For", "X-Forwarded-Host", "X-Forwarded-Proto"}

// newForwardingProxy is httputil.NewSingleHostReverseProxy without its own
// X-Forwarded-For append. forwardedHeadersMiddleware has written the
// X-Forwarded-* headers the app reads: the peer appended once behind a
// trusted proxy, or the peer alone. A Director-based proxy appends the peer
// again, so a handler that counts trustedProxies hops from the right (as
// clientIP does) read the proxy's address instead of the client's. The
// headers pass on as they are; rewrite (nil for none) adjusts the request
// further.
func newForwardingProxy(target *url.URL, rewrite func(*httputil.ProxyRequest)) *httputil.ReverseProxy {
	return &httputil.ReverseProxy{Rewrite: func(pr *httputil.ProxyRequest) {
		pr.SetURL(target)
		// SetURL points Host at the target; the app sees the host it was
		// asked for, as with NewSingleHostReverseProxy.
		pr.Out.Host = pr.In.Host
		// Rewrite starts without the inbound X-Forwarded-* headers.
		for _, name := range forwardedNames {
			if v, ok := pr.In.Header[name]; ok {
				pr.Out.Header[name] = append([]string(nil), v...)
			}
		}
		if rewrite != nil {
			rewrite(pr)
		}
	}}
}

// requestHeaders returns the request headers for a JS handler, including the
// Host header Go hoists out of r.Header.
func requestHeaders(r *http.Request) map[string][]string {
	h := make(map[string][]string, len(r.Header)+1)
	for k, v := range r.Header {
		h[k] = v
	}
	if r.Host != "" {
		h["Host"] = []string{r.Host}
	}
	return h
}

// writeHeaderPairs copies JS response headers: repeated names (Set-Cookie)
// are appended, everything else replaces what earlier layers set.
func writeHeaderPairs(h http.Header, pairs [][2]string) {
	seen := map[string]bool{}
	for _, p := range pairs {
		k := http.CanonicalHeaderKey(p[0])
		if strings.EqualFold(k, "Set-Cookie") {
			h.Add(k, p[1])
			continue
		}
		if !seen[k] {
			h.Del(k)
			seen[k] = true
		}
		h.Add(k, p[1])
	}
}

// streamWriteIdle is how long a streaming API response may go without
// producing a chunk before the server's write deadline closes it.
const streamWriteIdle = 5 * time.Minute

// extendStreamDeadline pushes the connection write deadline out so the
// server-wide WriteTimeout does not cut long-lived streaming responses.
func extendStreamDeadline(w http.ResponseWriter) {
	_ = http.NewResponseController(w).SetWriteDeadline(time.Now().Add(streamWriteIdle))
}

// extendAPIWriteDeadline lets an API request that may legitimately run longer
// than the server-wide WriteTimeout (a route with a long maxDuration) finish.
func extendAPIWriteDeadline(w http.ResponseWriter, budget time.Duration) {
	if budget+apiTimeoutGrace+10*time.Second <= serverWriteTimeout {
		return
	}
	_ = http.NewResponseController(w).SetWriteDeadline(time.Now().Add(budget + apiTimeoutGrace + 10*time.Second))
}

// deadlineWriter extends the write deadline on every write and flushes, for
// proxied streaming responses (SSE) through the API sidecar.
type deadlineWriter struct {
	http.ResponseWriter
	rc *http.ResponseController
}

func newDeadlineWriter(w http.ResponseWriter) *deadlineWriter {
	return &deadlineWriter{ResponseWriter: w, rc: http.NewResponseController(w)}
}

func (d *deadlineWriter) Write(p []byte) (int, error) {
	_ = d.rc.SetWriteDeadline(time.Now().Add(streamWriteIdle))
	return d.ResponseWriter.Write(p)
}

func (d *deadlineWriter) Flush()                      { _ = d.rc.Flush() }
func (d *deadlineWriter) Unwrap() http.ResponseWriter { return d.ResponseWriter }

// httpSink adapts an http.ResponseWriter to the QuickJS API runtime.
type httpSink struct {
	w       http.ResponseWriter
	method  string
	started bool
	wrote   int
}

func (s *httpSink) Start(status int, headers [][2]string) error {
	if status < 100 || status > 999 {
		status = http.StatusBadGateway
	}
	writeHeaderPairs(s.w.Header(), headers)
	s.started = true
	s.w.WriteHeader(status)
	return nil
}

func (s *httpSink) Write(p []byte) error {
	if s.method == http.MethodHead {
		return jsruntime.ErrStopStream
	}
	if s.wrote > 0 {
		extendStreamDeadline(s.w)
	}
	s.wrote++
	if _, err := s.w.Write(p); err != nil {
		return err
	}
	if f, ok := s.w.(http.Flusher); ok {
		f.Flush()
	}
	return nil
}

// genericAPIError is the production error body: no internals leak.
const genericAPIError = `{"error":"Internal Server Error"}`

// writeAPIFailure answers a request the API runtime could not serve and logs
// it. Dev responses include the message; production responses stay generic.
func writeAPIFailure(w http.ResponseWriter, r *http.Request, f *jsruntime.APIFailure, dev bool) {
	if f.Status == 499 {
		return
	}
	level := "API error"
	if f.Status == http.StatusNotFound || f.Status == http.StatusMethodNotAllowed {
		level = ""
	}
	if level != "" {
		msg := fmt.Sprintf("  %s%s%s %s %s -> %d: %s\n", cRed, level, cReset, r.Method, r.URL.Path, f.Status, f.Message)
		if dev && f.Stack != "" {
			msg += indentStack(f.Stack)
		}
		printAttributed(LogSrcAPI, true, msg)
	}
	if f.Started {
		return
	}
	w.Header().Set("Content-Type", "application/json")
	w.Header().Set("Cache-Control", "no-store")
	switch f.Status {
	case http.StatusNotFound:
		w.WriteHeader(http.StatusNotFound)
		_, _ = io.WriteString(w, `{"error":"API Route Not Found"}`)
	case http.StatusMethodNotAllowed:
		w.Header().Set("Allow", strings.Join(f.Allow, ", "))
		w.WriteHeader(http.StatusMethodNotAllowed)
		_, _ = io.WriteString(w, `{"error":"Method Not Allowed"}`)
	case http.StatusGatewayTimeout:
		w.WriteHeader(http.StatusGatewayTimeout)
		_, _ = io.WriteString(w, `{"error":"Gateway Timeout"}`)
	default:
		status := f.Status
		if status < 400 {
			status = http.StatusInternalServerError
		}
		w.WriteHeader(status)
		if dev {
			b, _ := json.Marshal(map[string]string{"error": "Internal Server Error", "details": f.Message})
			_, _ = w.Write(b)
		} else {
			_, _ = io.WriteString(w, genericAPIError)
		}
	}
}

func indentStack(stack string) string {
	var b strings.Builder
	for _, l := range strings.Split(strings.TrimSpace(stack), "\n") {
		b.WriteString("    ")
		b.WriteString(strings.TrimRight(l, "\r"))
		b.WriteString("\n")
	}
	return b.String()
}

// serveQuickJSAPI runs an /api request in the embedded runtime.
func serveQuickJSAPI(w http.ResponseWriter, r *http.Request, apiRT *jsruntime.APIRouteRuntime, dev bool) {
	var body []byte
	if r.Method != http.MethodGet && r.Method != http.MethodHead {
		b, err := readBodyLimited(r)
		if err != nil {
			w.Header().Set("Content-Type", "application/json")
			w.WriteHeader(http.StatusRequestEntityTooLarge)
			_, _ = io.WriteString(w, `{"error":"Request Entity Too Large"}`)
			return
		}
		body = b
	}
	sink := &httpSink{w: w, method: r.Method}
	fail := apiRT.Serve(r.Context(), jsruntime.APIRequest{
		URL:        requestFullURL(r),
		Method:     r.Method,
		Path:       r.URL.Path,
		Headers:    requestHeaders(r),
		Body:       body,
		RemoteAddr: clientIP(r),
	}, sink)
	if fail != nil {
		writeAPIFailure(w, r, fail, dev)
	}
}

// staticAssetExts are skipped by middleware that declares no matcher, so a
// request for a stylesheet or image never pays for a JS call.
var staticAssetExts = map[string]bool{
	".css": true, ".js": true, ".mjs": true, ".map": true, ".png": true, ".jpg": true, ".jpeg": true, ".gif": true,
	".svg": true, ".webp": true, ".avif": true, ".ico": true, ".woff": true, ".woff2": true, ".ttf": true, ".otf": true,
	".eot": true, ".mp4": true, ".webm": true, ".mp3": true, ".wav": true, ".ogg": true, ".wasm": true, ".txt": true,
	".xml": true, ".webmanifest": true, ".pdf": true, ".zip": true,
}

func isStaticAssetPath(p string) bool {
	return staticAssetExts[strings.ToLower(path.Ext(p))]
}

// skipsMiddleware reports whether a matcher-less middleware may be skipped for
// p. The extension alone is not enough: /api/files/x.pdf is a dynamic route
// that merely looks like a file, so the path must also resolve to a real file
// in the static layer and must not be an API route or server action.
func (g *middlewareGate) skipsMiddleware(p string) bool {
	if g.staticExists == nil || !isStaticAssetPath(p) {
		return false
	}
	if p == "/api" || strings.HasPrefix(p, "/api/") || strings.HasPrefix(p, "/__krate/") {
		return false
	}
	return g.staticExists(p)
}

// middlewareGate runs the user middleware in front of next. api selects the
// request kinds it applies to: pages always; /api and server actions too.
type middlewareGate struct {
	rt  *jsruntime.MiddlewareRuntime
	dev bool
	// sidecar fallback (Node/Bun/Deno) used when the embedded runtime is off.
	sidecarURL string
	file       string
	// required is set when the app has middleware: a missing module then
	// fails the request instead of letting it through.
	required bool
	// sidecarMatcher is what the sidecar last reported about the module's
	// matcher: 0 unknown, 1 none declared, 2 declared.
	sidecarMatcher atomic.Int32
	// fileState caches fileExists outside dev: 0 unknown, 1 present, 2 absent.
	fileState atomic.Int32
	// staticExists reports whether a URL path is a file served by the static
	// layer. Nil means nothing is: middleware then runs for every request.
	staticExists func(urlPath string) bool
	// secret is sent to the sidecar as X-Krate-Internal; the sidecar refuses
	// requests without it.
	secret string
	// sidecarReady, when set, holds sidecar-run middleware back until the
	// sidecar listens.
	sidecarReady *sidecarReady
	// buildAsset reports whether a URL path is a file the build generated
	// (hashed scripts and styles, chunks, /_krate/ output). Middleware never
	// runs for those, as Next apps exclude _next/static from their matcher.
	buildAsset func(urlPath string) bool
	// basePath is stripped from the page path a server action was posted from.
	basePath string
}

func (g *middlewareGate) wrap(next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		p := r.URL.Path
		if strings.HasPrefix(p, "/__krate/") && !strings.HasPrefix(p, "/__krate/action/") {
			next.ServeHTTP(w, r)
			return
		}
		if g.buildAsset != nil && g.buildAsset(p) {
			next.ServeHTTP(w, r)
			return
		}
		if g.rt != nil {
			if !g.rt.HasMatcher() && g.skipsMiddleware(p) {
				next.ServeHTTP(w, r)
				return
			}
			mwURL, mwPath := g.middlewareView(r)
			res := g.rt.ExecuteContext(r.Context(), jsruntime.MiddlewareRequest{
				URL:        mwURL,
				Method:     r.Method,
				Path:       mwPath,
				Headers:    requestHeaders(r),
				RemoteAddr: clientIP(r),
			})
			g.apply(w, r, next, res)
			return
		}
		if !g.fileExists() {
			if g.required {
				g.failMissing(w, r)
				return
			}
			next.ServeHTTP(w, r)
			return
		}
		// Until the sidecar reports a matcher, forward everything; once it says
		// there is none, static assets skip the round trip like the embedded
		// runtime does.
		if g.sidecarMatcher.Load() == 1 && g.skipsMiddleware(p) {
			next.ServeHTTP(w, r)
			return
		}
		g.viaSidecar(w, r, next)
	})
}

func isActionPath(p string) bool { return strings.HasPrefix(p, "/__krate/action/") }

// middlewareView is the URL and path middleware sees. A server action POST
// shows the page it was posted from (the __krate_return permalink, the
// client's X-Krate-Return header, or the Referer), as Next posts actions to the
// page URL itself; the action still runs at its own endpoint. Without a
// same-origin page the action path is shown.
func (g *middlewareGate) middlewareView(r *http.Request) (string, string) {
	if r.Method != http.MethodPost || !isActionPath(r.URL.Path) {
		return requestFullURL(r), r.URL.Path
	}
	ret := actionPageOf(r)
	u, err := url.Parse(ret)
	if ret == "" || err != nil || u.Path == "" {
		return requestFullURL(r), r.URL.Path
	}
	strip := func(p string) string {
		if b := g.basePath; b != "" {
			switch {
			case p == b:
				return "/"
			case strings.HasPrefix(p, b+"/"):
				return p[len(b):]
			}
		}
		return p
	}
	p, page := strip(u.Path), strip(u.EscapedPath())
	if u.RawQuery != "" {
		page += "?" + u.RawQuery
	}
	return requestBaseURL(r) + page, p
}

// actionPageOf is the same-origin page a server action POST came from, or "".
func actionPageOf(r *http.Request) string {
	ret := sanitizeActionReturn(r.URL.Query().Get("__krate_return"), r)
	if ret == "" {
		ret = sanitizeActionReturn(r.Header.Get("X-Krate-Return"), r)
	}
	if ret == "" {
		ret = sanitizeActionReturn(r.Header.Get("Referer"), r)
	}
	return ret
}

// fileExists reports whether the middleware module is on disk. Outside dev it
// cannot change while serving, so the answer is read once.
func (g *middlewareGate) fileExists() bool {
	if !g.dev {
		if s := g.fileState.Load(); s != 0 {
			return s == 1
		}
	}
	_, err := os.Stat(g.file)
	if !g.dev {
		if err == nil {
			g.fileState.Store(1)
		} else {
			g.fileState.Store(2)
		}
	}
	return err == nil
}

func (g *middlewareGate) apply(w http.ResponseWriter, r *http.Request, next http.Handler, res jsruntime.MiddlewareResult) {
	switch res.Action {
	case jsruntime.MiddlewareError:
		msg := res.Error
		fmt.Fprintf(os.Stderr, "  %sMiddleware error:%s %s %s: %s\n", cRed, cReset, r.Method, r.URL.Path, msg)
		if g.dev && res.Stack != "" {
			fmt.Fprint(os.Stderr, indentStack(res.Stack))
		}
		if g.dev {
			reportServerCrash("Middleware", fmt.Sprintf("%s %s: %s", r.Method, r.URL.Path, msg), res.Stack)
		}
		// Fail closed: continuing would turn a broken auth check into an
		// unauthenticated request.
		w.Header().Set("Cache-Control", "no-store")
		if g.dev {
			http.Error(w, "middleware failed: "+msg, http.StatusServiceUnavailable)
		} else {
			http.Error(w, "middleware failed", http.StatusServiceUnavailable)
		}
	case jsruntime.MiddlewareResponse:
		if g.dev {
			clearServerCrash("Middleware")
		}
		if res.Status >= 300 && res.Status < 400 && r.Method == http.MethodPost && isActionPath(r.URL.Path) && actionPageOf(r) == "" {
			// Middleware saw the action path, not a page; following its
			// redirect would land on a URL that cannot take the POST.
			w.Header().Set("Cache-Control", "no-store")
			http.Error(w, "server action posted without a page (no Referer or X-Krate-Return header), so middleware could not decide; it answered with a redirect that is not followed", http.StatusBadRequest)
			return
		}
		writeHeaderPairs(w.Header(), stripMiddlewareHeaders(res.Headers))
		status := res.Status
		if status < 100 || status > 999 {
			status = http.StatusInternalServerError
		}
		w.WriteHeader(status)
		if len(res.Body) > 0 && r.Method != http.MethodHead {
			_, _ = w.Write(res.Body)
		}
	case jsruntime.MiddlewareContinue:
		if g.dev {
			clearServerCrash("Middleware")
		}
		writeHeaderPairs(w.Header(), applyRequestOverrides(r, res.Headers))
		// A server action runs where it was posted; a rewrite computed for the
		// page it came from must not move it.
		if res.Rewrite != "" && !isActionPath(r.URL.Path) {
			r = r.WithContext(context.WithValue(r.Context(), requestedPathKey{}, requestedPath(r)))
			applyRewrite(r, res.Rewrite)
		}
		next.ServeHTTP(w, r)
	default:
		next.ServeHTTP(w, r)
	}
}

const (
	mwOverrideHeaders = "x-middleware-override-headers"
	mwRequestPrefix   = "x-middleware-request-"
)

// applyRequestOverrides applies Next's request-header override protocol that
// NextResponse.next({ request: { headers } }) produces: the override list
// names the headers the downstream request keeps, and each value comes from an
// x-middleware-request-<name> header. Cookies set through NextResponse
// (x-middleware-set-cookie) join the request cookies. It returns the response
// headers without the x-middleware-* protocol headers, which never reach the
// client.
func applyRequestOverrides(r *http.Request, pairs [][2]string) [][2]string {
	var keep map[string]bool
	vals := map[string]string{}
	var setCookies []string
	out := make([][2]string, 0, len(pairs))
	for _, p := range pairs {
		k := strings.ToLower(p[0])
		switch {
		case k == mwSetCookie:
			setCookies = append(setCookies, p[1])
		case k == mwOverrideHeaders:
			keep = map[string]bool{}
			for _, n := range strings.Split(p[1], ",") {
				if n = strings.ToLower(strings.TrimSpace(n)); n != "" {
					keep[n] = true
				}
			}
		case strings.HasPrefix(k, mwRequestPrefix):
			vals[strings.TrimPrefix(k, mwRequestPrefix)] = p[1]
		case isMiddlewareProtocolHeader(k):
			// the rest of the protocol (x-middleware-next, ...) is dropped
		default:
			out = append(out, p)
		}
	}
	defer mergeMiddlewareCookies(r, setCookies)
	if keep == nil {
		return out
	}
	for name := range r.Header {
		if !keep[strings.ToLower(name)] {
			delete(r.Header, name)
		}
	}
	for name, v := range vals {
		if keep[name] && name != "host" {
			r.Header.Set(name, v)
		}
	}
	return out
}

// applyRewrite points the request at another path (x-middleware-rewrite).
func applyRewrite(r *http.Request, target string) {
	if i := strings.Index(target, "://"); i >= 0 {
		rest := target[i+3:]
		if j := strings.IndexByte(rest, '/'); j >= 0 {
			target = rest[j:]
		} else {
			target = "/"
		}
	}
	p, q := target, ""
	if i := strings.IndexByte(target, '?'); i >= 0 {
		p, q = target[:i], target[i+1:]
	}
	if !strings.HasPrefix(p, "/") {
		p = "/" + p
	}
	r.URL.Path = rewriteTargetPath(p)
	r.URL.RawPath = ""
	if q != "" {
		r.URL.RawQuery = q
	}
}

// viaSidecar asks the Node/Bun/Deno API sidecar to run the middleware.
func (g *middlewareGate) viaSidecar(w http.ResponseWriter, r *http.Request, next http.Handler) {
	hdrs := make(map[string][]string)
	for k, v := range requestHeaders(r) {
		hdrs[k] = v
	}
	mwURL, mwPath := g.middlewareView(r)
	payload, _ := json.Marshal(map[string]any{
		"url":     mwURL,
		"method":  r.Method,
		"path":    mwPath,
		"headers": hdrs,
	})
	if g.sidecarReady != nil && !g.sidecarReady.up.Load() && !g.sidecarReady.wait(r.Context()) {
		g.sidecarReady.unavailable(w, r)
		return
	}
	resp, err := sidecarPost(r.Context(), g.sidecarURL, payload, g.secret)
	if err != nil {
		fmt.Fprintf(os.Stderr, "  %sMiddleware unavailable:%s %v\n", cRed, cReset, err)
		w.Header().Set("Cache-Control", "no-store")
		http.Error(w, "middleware unavailable", http.StatusServiceUnavailable)
		return
	}
	var out struct {
		Action  string      `json:"action"`
		Status  int         `json:"status"`
		Headers [][2]string `json:"headers"`
		Body    string      `json:"body"`
		Rewrite string      `json:"rewrite"`
		Error   string      `json:"error"`
		Matcher bool        `json:"matcher"`
	}
	if err := json.Unmarshal(resp, &out); err != nil {
		w.Header().Set("Cache-Control", "no-store")
		http.Error(w, "middleware failed", http.StatusServiceUnavailable)
		return
	}
	if out.Matcher {
		g.sidecarMatcher.Store(2)
	} else if out.Error == "" {
		g.sidecarMatcher.Store(1)
	}
	res := jsruntime.MiddlewareResult{Status: out.Status, Headers: out.Headers, Rewrite: out.Rewrite, Error: out.Error, Body: []byte(out.Body)}
	switch {
	case out.Error != "" || out.Action == "error":
		res.Action = jsruntime.MiddlewareError
	case out.Action == "response":
		res.Action = jsruntime.MiddlewareResponse
	default:
		res.Action = jsruntime.MiddlewareContinue
	}
	g.apply(w, r, next, res)
}

func sidecarPost(ctx context.Context, url string, payload []byte, secret string) ([]byte, error) {
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, url, bytes.NewReader(payload))
	if err != nil {
		return nil, err
	}
	req.Header.Set("Content-Type", "application/json")
	if secret != "" {
		req.Header.Set(internalSecretHeader, secret)
	}
	resp, err := sidecarClient.Do(req)
	if err != nil {
		return nil, err
	}
	defer resp.Body.Close()
	b, err := io.ReadAll(resp.Body)
	if err != nil {
		return nil, err
	}
	if resp.StatusCode != http.StatusOK {
		return nil, errors.New("sidecar returned " + resp.Status)
	}
	return b, nil
}

// writeGoMethodResponse answers a method a Go-only route does not define:
// automatic OPTIONS (204 + Allow) or 405 + Allow. It reports false when the
// route accepts every method (nothing to answer here).
func writeGoMethodResponse(w http.ResponseWriter, r *http.Request, allowed []string) bool {
	if len(allowed) == 1 && allowed[0] == "*" {
		return false
	}
	w.Header().Set("Allow", strings.Join(allowed, ", "))
	w.Header().Set("Content-Type", "application/json")
	if r.Method == http.MethodOptions {
		w.WriteHeader(http.StatusNoContent)
		return true
	}
	w.WriteHeader(http.StatusMethodNotAllowed)
	_, _ = io.WriteString(w, `{"error":"Method Not Allowed"}`)
	return true
}
