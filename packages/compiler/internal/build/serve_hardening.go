package build

import (
	"bufio"
	"context"
	"fmt"
	"io"
	"io/fs"
	"log/slog"
	"net"
	"net/http"
	"net/url"
	"os"
	"path"
	"path/filepath"
	"regexp"
	"runtime/debug"
	"sort"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"time"

	"github.com/klauspost/compress/gzip"
	"github.com/kratejs/krate/packages/compiler/internal/config"
	"github.com/kratejs/krate/packages/compiler/internal/deploy"
	"github.com/kratejs/krate/packages/compiler/internal/sitepath"
)

// Logger is the process-wide structured logger for the serving layer. Default
// level is Info; SetVerboseLogging raises it to Debug. Request logs render as a
// compact styled line (prettyHandler), while panics and diagnostics stay
// structured. Writes to stdout to match the CLI's build output.
var Logger = newLogger(false)

// SetVerboseLogging switches the serving logger between Info and Debug.
func SetVerboseLogging(verbose bool) {
	Logger = newLogger(verbose)
}

// HTTP server tuning. These bound how long a single request may take so a slow
// or malicious client cannot pin a goroutine (or the whole process) forever.
// SSE (live reload) and streaming regions explicitly extend their deadlines.
const (
	serverReadHeaderTimeout = 10 * time.Second
	serverReadTimeout       = 30 * time.Second
	// serverWriteTimeout must exceed the longest server-side render. Streaming
	// handlers extend the deadline themselves, so this only caps non-streaming
	// responses.
	serverWriteTimeout = 60 * time.Second
	serverIdleTimeout  = 120 * time.Second

	// serverMaxHeaderBytes caps the request line and headers. Go's default is
	// 1 MiB, far more than any real client sends (cookies included).
	serverMaxHeaderBytes = 64 << 10

	// shutdownGrace bounds graceful shutdown before the server is forced closed.
	shutdownGrace = 15 * time.Second
)

// sidecarClient is the shared HTTP client for talking to local sidecars (SSR
// renderer, API/middleware). It has a bounded timeout so a wedged sidecar can't
// hang a request goroutine forever.
var sidecarClient = &http.Client{Timeout: 30 * time.Second}

// regionClient talks to the SSR renderer's /__krate/regions endpoint. Its
// transport keeps a large pool of idle keep-alive connections so a clustered
// renderer (ssr.rendererWorkers) actually receives traffic on every worker - the
// default transport's 2-per-host idle pool would pin requests to one or two.
var regionClient = &http.Client{
	Timeout: 30 * time.Second,
	Transport: &http.Transport{
		DialContext:  (&net.Dialer{Timeout: 5 * time.Second, KeepAlive: 30 * time.Second}).DialContext,
		MaxIdleConns: 512,
		// Bound cold bursts before they overflow the renderer listen queue.
		// Transport waits for a reusable connection within the request deadline.
		MaxConnsPerHost:     96,
		MaxIdleConnsPerHost: 96,
		IdleConnTimeout:     90 * time.Second,
	},
}

// Bound simultaneous starts to avoid overflowing the local API listener
// during a cold burst. A completed dial can still be queued for accept. Hold
// through the response headers or a short startup window, whichever comes
// first, so streams and handlers making nested requests cannot starve peers.
type apiTransport struct {
	*http.Transport
	starts chan struct{}
}

func newAPITransport(header time.Duration) *apiTransport {
	return &apiTransport{newSidecarTransportTimeout(header), make(chan struct{}, 96)}
}

func (t *apiTransport) RoundTrip(r *http.Request) (*http.Response, error) {
	// Limit queueing to the same five seconds allowed for a local dial.
	ctx, cancel := context.WithTimeout(r.Context(), 5*time.Second)
	defer cancel()
	select {
	case t.starts <- struct{}{}:
		release := sync.OnceFunc(func() { <-t.starts })
		timer := time.AfterFunc(50*time.Millisecond, release)
		defer timer.Stop()
		defer release()
		return t.Transport.RoundTrip(r)
	case <-ctx.Done():
		if r.Body != nil {
			_ = r.Body.Close()
		}
		return nil, ctx.Err()
	}
}

// newSidecarTransport builds a reverse-proxy transport with bounded dial and
// response-header timeouts, so a hung upstream cannot pin a request forever.
func newSidecarTransport() *http.Transport {
	return newSidecarTransportTimeout(30 * time.Second)
}

// newSidecarTransportTimeout is newSidecarTransport with the given wait for
// response headers, for the Node API sidecar whose routes may set maxDuration.
func newSidecarTransportTimeout(header time.Duration) *http.Transport {
	return &http.Transport{
		Proxy:                 http.ProxyFromEnvironment,
		DialContext:           (&net.Dialer{Timeout: 5 * time.Second, KeepAlive: 30 * time.Second}).DialContext,
		ForceAttemptHTTP2:     true,
		MaxIdleConns:          200,
		MaxIdleConnsPerHost:   128,
		IdleConnTimeout:       90 * time.Second,
		TLSHandshakeTimeout:   5 * time.Second,
		ResponseHeaderTimeout: header,
	}
}

// basePathMiddleware mounts the whole site under a URL prefix (e.g. "/docs").
// Requests under the prefix are stripped before routing; requests outside it are
// redirected (GET/HEAD) or 404'd. Internal endpoints and health probes stay at
// the root so orchestration is unaffected.
//
// Everything behind the prefix sees base-less paths, so a root-relative
// Location it answers with ("/login") is in that same space and gets the
// prefix on the way out. Redirect rules with basePath: false are matched here,
// against the full path, and their destination is sent as written.
func basePathMiddleware(basePath string, redirects []config.Redirect, next http.Handler) http.Handler {
	if basePath == "" {
		return next
	}
	var outsideRules []config.Redirect
	for _, rd := range redirects {
		if !rd.InBasePath() {
			outsideRules = append(outsideRules, rd)
		}
	}
	outside := compileRedirects(outsideRules)
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		p := r.URL.Path
		if strings.HasPrefix(p, "/__krate/") || p == "/healthz" || p == "/readyz" {
			next.ServeHTTP(w, r)
			return
		}
		if serveConfigRedirect(w, r, p, outside) {
			return
		}
		switch {
		case p == basePath || p == basePath+"/":
			r.URL.Path = "/"
		case strings.HasPrefix(p, basePath+"/"):
			r.URL.Path = p[len(basePath):]
		default:
			if r.Method == http.MethodGet || r.Method == http.MethodHead {
				dest := basePath + p
				if !strings.HasPrefix(p, "/") {
					dest = basePath + "/" + p
				}
				http.Redirect(w, r, dest, http.StatusTemporaryRedirect)
				return
			}
			http.NotFound(w, r)
			return
		}
		r.URL.RawPath = ""
		next.ServeHTTP(&baseLocationWriter{ResponseWriter: w, base: basePath}, r)
	})
}

// baseLocationWriter adds the base path to a root-relative Location header
// before it is sent.
type baseLocationWriter struct {
	http.ResponseWriter
	base        string
	wroteHeader bool
}

func (bw *baseLocationWriter) prefixLocation() {
	if bw.wroteHeader {
		return
	}
	bw.wroteHeader = true
	h := bw.ResponseWriter.Header()
	if loc := h.Get("Location"); sitepath.IsRootRelative(loc) {
		h.Set("Location", sitepath.Join(bw.base, loc))
	}
}

func (bw *baseLocationWriter) WriteHeader(code int) {
	// 1xx responses (103 Early Hints) are not final; the Location check waits
	// for the real status.
	if code >= 200 {
		bw.prefixLocation()
	}
	bw.ResponseWriter.WriteHeader(code)
}

func (bw *baseLocationWriter) Write(b []byte) (int, error) {
	bw.prefixLocation()
	return bw.ResponseWriter.Write(b)
}

func (bw *baseLocationWriter) Flush() {
	bw.prefixLocation()
	if f, ok := bw.ResponseWriter.(http.Flusher); ok {
		f.Flush()
	}
}

func (bw *baseLocationWriter) Hijack() (net.Conn, *bufio.ReadWriter, error) {
	if hj, ok := bw.ResponseWriter.(http.Hijacker); ok {
		return hj.Hijack()
	}
	return nil, nil, http.ErrNotSupported
}

// Unwrap lets http.ResponseController reach the underlying writer.
func (bw *baseLocationWriter) Unwrap() http.ResponseWriter { return bw.ResponseWriter }

// bodyLimitMiddleware caps the request body via http.MaxBytesReader, which also
// makes over-limit reads fail (a handler can return 413) instead of silently
// truncating.
func bodyLimitMiddleware(limit int64, next http.Handler) http.Handler {
	if limit <= 0 {
		return next
	}
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Body != nil {
			r.Body = http.MaxBytesReader(w, r.Body, limit)
		}
		next.ServeHTTP(w, r)
	})
}

// corsMiddleware applies the configured CORS policy. Disabled by default.
func corsMiddleware(cfg *config.Config, next http.Handler) http.Handler {
	c := cfg.CORS
	if !c.Enabled {
		return next
	}
	origins := c.Origins
	if len(origins) == 0 {
		origins = []string{"*"}
	}
	allowAll := len(origins) == 1 && origins[0] == "*"
	hasWildcard := false
	for _, o := range origins {
		if o == "*" {
			hasWildcard = true
			break
		}
	}
	methods := strings.Join(nonEmpty(c.Methods, []string{"GET", "POST", "PUT", "PATCH", "DELETE", "OPTIONS"}), ", ")
	headers := strings.Join(nonEmpty(c.Headers, []string{"Content-Type", "Authorization"}), ", ")

	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		origin := r.Header.Get("Origin")
		allowed := ""
		// With an origin list the headers depend on Origin even when this
		// request gets none (a disallowed origin): a cache must not hand that
		// answer to an allowed origin, so Vary goes on every response.
		if !allowAll {
			w.Header().Add("Vary", "Origin")
		}
		switch {
		case allowAll && c.Credentials:
			// A wildcard cannot be combined with credentials: reflecting any
			// origin here would let any site make credentialed requests.
		case allowAll:
			allowed = "*"
		case origin != "" && originAllowed(origin, origins) && !(c.Credentials && hasWildcard):
			allowed = origin
		}
		if allowed != "" {
			h := w.Header()
			h.Set("Access-Control-Allow-Origin", allowed)
			h.Set("Access-Control-Allow-Methods", methods)
			h.Set("Access-Control-Allow-Headers", headers)
			if c.Credentials {
				h.Set("Access-Control-Allow-Credentials", "true")
			}
			if c.MaxAge > 0 {
				h.Set("Access-Control-Max-Age", strconv.Itoa(c.MaxAge))
			}
		}
		// Preflight: short-circuit (only when it is actually a preflight).
		if r.Method == http.MethodOptions && r.Header.Get("Access-Control-Request-Method") != "" {
			if !allowAll {
				w.Header().Add("Vary", "Access-Control-Request-Method, Access-Control-Request-Headers")
			}
			w.WriteHeader(http.StatusNoContent)
			return
		}
		next.ServeHTTP(w, r)
	})
}

// originAllowed reports whether origin matches any allowed pattern (exact, or a
// "*" entry).
func originAllowed(origin string, origins []string) bool {
	for _, o := range origins {
		if o == "*" || strings.EqualFold(o, origin) {
			return true
		}
	}
	return false
}

func nonEmpty(v, fallback []string) []string {
	if len(v) == 0 {
		return fallback
	}
	return v
}

// newHTTPServer builds the main server with hardened timeouts.
func newHTTPServer(handler http.Handler) *http.Server {
	return &http.Server{
		Handler:           handler,
		ReadHeaderTimeout: serverReadHeaderTimeout,
		ReadTimeout:       serverReadTimeout,
		WriteTimeout:      serverWriteTimeout,
		IdleTimeout:       serverIdleTimeout,
		MaxHeaderBytes:    serverMaxHeaderBytes,
	}
}

// request IDs + logging

var requestSeq atomic.Uint64

type requestIDKey struct{}

// requestIDMiddleware assigns each request a short, unique ID and exposes it on
// the response and request context so logs and error responses can correlate.
func requestIDMiddleware(next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		id := fmt.Sprintf("req-%d", requestSeq.Add(1))
		w.Header().Set("X-Request-Id", id)
		next.ServeHTTP(w, r.WithContext(context.WithValue(r.Context(), requestIDKey{}, id)))
	})
}

func requestIDFrom(ctx context.Context) string {
	if v, ok := ctx.Value(requestIDKey{}).(string); ok {
		return v
	}
	return ""
}

// panicRecoveryMiddleware catches panics from downstream handlers so a single
// bad request cannot take the whole process down. It logs the panic and stack
// and returns 500 (JSON for /api/*, plain text otherwise). http.ErrAbortHandler
// is the exception: httputil.ReverseProxy and net/http use it to abort a
// response whose client went away, so it is passed back up to net/http, which
// closes the connection without logging and without a 500 after headers.
func panicRecoveryMiddleware(logger *slog.Logger, next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		defer func() {
			if rec := recover(); rec != nil {
				if rec == http.ErrAbortHandler {
					panic(rec)
				}
				logger.Error("panic recovered",
					"id", requestIDFrom(r.Context()),
					"method", r.Method,
					"path", r.URL.Path,
					"panic", fmt.Sprint(rec),
					"stack", string(debug.Stack()),
				)
				if strings.HasPrefix(r.URL.Path, "/api/") {
					w.Header().Set("Content-Type", "application/json")
					w.WriteHeader(http.StatusInternalServerError)
					_, _ = io.WriteString(w, `{"error":"Internal Server Error"}`)
					return
				}
				http.Error(w, "Internal Server Error", http.StatusInternalServerError)
			}
		}()
		next.ServeHTTP(w, r)
	})
}

// security headers (1.4)

// securityHeadersMiddleware applies safe defaults. Nothing here breaks static
// sites; HSTS is only emitted for https base URLs.
func securityHeadersMiddleware(cfg *config.Config, next http.Handler) http.Handler {
	sec := cfg.Security
	nosniff := sec.ContentTypeOptions == nil || *sec.ContentTypeOptions
	frame := headerOrDefault(sec.FrameOptions, "DENY")
	referrer := headerOrDefault(sec.ReferrerPolicy, "strict-origin-when-cross-origin")
	permissions := headerOrDefault(sec.PermissionsPolicy, "camera=(), microphone=(), geolocation=()")
	hsts := sec.HSTS
	if hsts == "" && strings.HasPrefix(strings.ToLower(cfg.SEO.BaseURL), "https://") {
		hsts = "max-age=31536000; includeSubDomains"
	}
	csp := buildCSPHeader(cfg)

	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		h := w.Header()
		if nosniff {
			h.Set("X-Content-Type-Options", "nosniff")
		}
		setHeaderUnlessDisabled(h, "X-Frame-Options", frame)
		setHeaderUnlessDisabled(h, "Referrer-Policy", referrer)
		setHeaderUnlessDisabled(h, "Permissions-Policy", permissions)
		setHeaderUnlessDisabled(h, "Strict-Transport-Security", hsts)
		if csp != "" {
			h.Set("Content-Security-Policy", csp)
		}
		next.ServeHTTP(w, r)
	})
}

func headerOrDefault(v, def string) string {
	if v == "" {
		return def
	}
	return v
}

func setHeaderUnlessDisabled(h http.Header, name, value string) {
	if value == "" || config.HeaderDisabled(value) {
		return
	}
	h.Set(name, value)
}

// customHeadersMiddleware applies user-configured response headers (config
// `headers: [{ source, headers }]`) for requests whose path and conditions
// match. The rules are applied when the response header is written, so they
// win over a header the handler set itself (a static file's Cache-Control, a
// page's Content-Type), as in Next. The one exception is the immutable
// Cache-Control Krate gives its own content-hashed assets.
func customHeadersMiddleware(rules []config.HeaderRule, next http.Handler) http.Handler {
	compiled := compileHeaderRules(rules)
	if len(compiled) == 0 {
		return next
	}
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		var matched []map[string]string
		for _, rule := range compiled {
			if _, _, ok := rule.match(r, r.URL.Path); ok {
				matched = append(matched, rule.rule.Headers)
			}
		}
		if len(matched) == 0 {
			next.ServeHTTP(w, r)
			return
		}
		next.ServeHTTP(&customHeaderWriter{ResponseWriter: w, rules: matched}, r)
	})
}

// immutableCacheControl is the Cache-Control of a content-hashed asset.
const immutableCacheControl = "public, max-age=31536000, immutable"

// customHeaderWriter applies the matched header rules just before the status
// line is written.
type customHeaderWriter struct {
	http.ResponseWriter
	rules   []map[string]string
	applied bool
}

func (cw *customHeaderWriter) apply() {
	if cw.applied {
		return
	}
	cw.applied = true
	h := cw.ResponseWriter.Header()
	keepCache := h.Get("Cache-Control") == immutableCacheControl
	for _, rule := range cw.rules {
		for k, v := range rule {
			switch {
			case keepCache && strings.EqualFold(k, "Cache-Control"):
			case strings.EqualFold(k, "Vary"):
				if !strings.Contains(strings.ToLower(strings.Join(h.Values("Vary"), ",")), strings.ToLower(v)) {
					h.Add("Vary", v)
				}
			default:
				h.Set(k, v)
			}
		}
	}
}

func (cw *customHeaderWriter) WriteHeader(code int) {
	// 1xx responses (103 Early Hints) are not final.
	if code >= 200 {
		cw.apply()
	}
	cw.ResponseWriter.WriteHeader(code)
}

func (cw *customHeaderWriter) Write(b []byte) (int, error) {
	cw.apply()
	return cw.ResponseWriter.Write(b)
}

func (cw *customHeaderWriter) Flush() {
	cw.apply()
	if f, ok := cw.ResponseWriter.(http.Flusher); ok {
		f.Flush()
	}
}

func (cw *customHeaderWriter) Hijack() (net.Conn, *bufio.ReadWriter, error) {
	if hj, ok := cw.ResponseWriter.(http.Hijacker); ok {
		return hj.Hijack()
	}
	return nil, nil, http.ErrNotSupported
}

// Unwrap lets http.ResponseController reach the underlying writer.
func (cw *customHeaderWriter) Unwrap() http.ResponseWriter { return cw.ResponseWriter }

// buildCSPHeader returns the CSP directive for the HTTP header. A user-supplied
// directive wins; otherwise, when enabled, a conservative default is emitted.
// Unlike the meta-tag CSP this can carry frame-ancestors.
func buildCSPHeader(cfg *config.Config) string {
	if !cfg.CSP.Enabled {
		return ""
	}
	if d := strings.TrimSpace(cfg.CSP.Directive); d != "" {
		return d
	}
	return "frame-ancestors 'none'"
}

// compression (4.3, static path)

// compressibleType reports whether a content type benefits from gzip. Already
// compressed formats (images, fonts, wasm, zip) are excluded.
func compressibleType(ct string) bool {
	ct = strings.ToLower(ct)
	switch {
	case strings.HasPrefix(ct, "text/"):
		return true
	case strings.Contains(ct, "javascript"):
		return true
	case strings.Contains(ct, "json"):
		return true
	case strings.Contains(ct, "svg"):
		return true
	case strings.Contains(ct, "xml"):
		return true
	default:
		return false
	}
}

// acceptsEncoding reports whether an Accept-Encoding header value allows the
// given content-coding (honoring q=0 to exclude it, and "*" as a wildcard).
func acceptsEncoding(header, coding string) bool {
	wildcard := -1.0
	for _, part := range strings.Split(header, ",") {
		part = strings.TrimSpace(part)
		if part == "" {
			continue
		}
		token, q := part, 1.0
		if i := strings.IndexByte(part, ';'); i >= 0 {
			token = strings.TrimSpace(part[:i])
			for _, param := range strings.Split(part[i+1:], ";") {
				param = strings.TrimSpace(param)
				if rest, ok := strings.CutPrefix(param, "q="); ok {
					if v, err := strconv.ParseFloat(strings.TrimSpace(rest), 64); err == nil {
						q = v
					}
				}
			}
		}
		if strings.EqualFold(token, coding) {
			return q > 0
		}
		if token == "*" {
			wildcard = q
		}
	}
	return wildcard > 0
}

// gzipMiddleware gzips compressible responses when the client advertises gzip
// support, and marks every compressible response `Vary: Accept-Encoding` so a
// cache never serves an uncompressed body to a client that accepts gzip.
// Because the Content-Type is set by the downstream handler immediately before
// WriteHeader, the decision is made on the first WriteHeader/Write.
func gzipMiddleware(next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		gw := &gzipResponseWriter{
			ResponseWriter: w,
			// A Range request is answered with raw bytes of the identity
			// representation, so it is never compressed on the fly.
			wantsGzip: r.Header.Get("Range") == "" && acceptsEncoding(r.Header.Get("Accept-Encoding"), "gzip"),
		}
		defer gw.close()
		next.ServeHTTP(gw, r)
	})
}

// gzipWriterPool reuses gzip writers across responses; each one carries a
// large flate state that is costly to allocate per request.
var gzipWriterPool = sync.Pool{New: func() any { return gzip.NewWriter(io.Discard) }}

type gzipResponseWriter struct {
	http.ResponseWriter
	zw          *gzip.Writer // nil until gzip is chosen and again after close
	decided     bool
	wantsGzip   bool
	useGzip     bool
	wroteHeader bool
	dirty       bool // bytes written to zw since its last flush
}

func (g *gzipResponseWriter) decide(status int) {
	if g.decided {
		return
	}
	g.decided = true
	if !compressibleType(g.Header().Get("Content-Type")) {
		return
	}
	addVary(g.Header(), "Accept-Encoding")
	// Already encoded (a precompressed sibling) or a partial response: gzipping
	// either would corrupt the body or its Content-Range.
	if !g.wantsGzip || g.Header().Get("Content-Encoding") != "" || status == http.StatusPartialContent || g.Header().Get("Content-Range") != "" {
		return
	}
	g.useGzip = true
	g.Header().Del("Content-Length")
	g.Header().Set("Content-Encoding", "gzip")
	g.zw = gzipWriterPool.Get().(*gzip.Writer)
	g.zw.Reset(g.ResponseWriter)
}

func (g *gzipResponseWriter) WriteHeader(code int) {
	if g.wroteHeader {
		return
	}
	g.decide(code)
	g.wroteHeader = true
	g.ResponseWriter.WriteHeader(code)
}

func (g *gzipResponseWriter) Write(b []byte) (int, error) {
	if !g.wroteHeader {
		g.WriteHeader(http.StatusOK)
	}
	if g.useGzip {
		if g.zw == nil {
			return 0, io.ErrClosedPipe
		}
		if len(b) > 0 {
			g.dirty = true
		}
		return g.zw.Write(b)
	}
	return g.ResponseWriter.Write(b)
}

func (g *gzipResponseWriter) Flush() {
	if !g.wroteHeader {
		g.WriteHeader(http.StatusOK)
	} else {
		g.decide(http.StatusOK)
	}
	if g.useGzip && g.zw != nil && g.dirty {
		g.zw.Flush()
		g.dirty = false
	}
	if f, ok := g.ResponseWriter.(http.Flusher); ok {
		f.Flush()
	}
}

func (g *gzipResponseWriter) Unwrap() http.ResponseWriter { return g.ResponseWriter }

// close finishes the stream and returns the writer to the pool. It is safe to
// call twice; the writer is never used after it is returned.
func (g *gzipResponseWriter) close() {
	zw := g.zw
	if zw == nil {
		return
	}
	g.zw = nil
	zw.Close()
	zw.Reset(io.Discard)
	gzipWriterPool.Put(zw)
}

// precompressedMiddleware serves a build-time precompressed sibling (`.br` or
// `.gz`, from `krate build --precompress`) for a static asset when the client
// accepts that coding, preferring brotli. Requests with no sibling fall through
// to the next handler, so dynamic responses still get on-the-fly gzip. The
// remote content-coding is fixed before ServeContent so Range/HEAD work on the
// compressed bytes.
func precompressedMiddleware(root string, next http.Handler) http.Handler {
	return precompressedMiddlewareIf(root, nil, next)
}

// precompressedMiddlewareIf is precompressedMiddleware with a skip predicate.
// It must wrap only the final static file handler (after middleware, redirects
// and the request-time page decision), never the whole chain: a sibling is a
// build-time snapshot and would bypass all of those. skip reports requests that
// must not use a sibling (request-time pages whose baked HTML is only a shell).
func precompressedMiddlewareIf(root string, skip func(*http.Request) bool, next http.Handler) http.Handler {
	root = filepath.Clean(root)
	idx := lookupOutIndex(root)
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if (r.Method != http.MethodGet && r.Method != http.MethodHead) || (skip != nil && skip(r)) {
			next.ServeHTTP(w, r)
			return
		}
		var f http.File
		var fi fs.FileInfo
		var base string
		var enc string
		ae := r.Header.Get("Accept-Encoding")
		if idx != nil {
			rel, ok := idx.precompressedRel(r.URL.Path)
			if !ok {
				next.ServeHTTP(w, r)
				return
			}
			wantBr, wantGz := acceptsEncoding(ae, "br"), acceptsEncoding(ae, "gzip")
			switch {
			case wantBr && idx.isFile(rel+".br"):
				enc = "br"
			case wantGz && idx.isFile(rel+".gz"):
				enc = "gzip"
			default:
				next.ServeHTTP(w, r)
				return
			}
			base = rel
			var err error
			if f, err = idx.open(rel + precompressedSuffix(enc)); err != nil {
				next.ServeHTTP(w, r)
				return
			}
			defer f.Close()
			fi, _ = f.Stat()
		} else {
			full, ok := precompressedBase(root, r.URL.Path)
			if !ok {
				next.ServeHTTP(w, r)
				return
			}
			var pok bool
			enc, base, pok = pickPrecompressed(full, acceptsEncoding(ae, "br"), acceptsEncoding(ae, "gzip"))
			if !pok {
				next.ServeHTTP(w, r)
				return
			}
			osf, err := os.Open(base + precompressedSuffix(enc))
			if err != nil {
				next.ServeHTTP(w, r)
				return
			}
			defer osf.Close()
			f = osf
			fi, err = f.Stat()
			if err != nil {
				next.ServeHTTP(w, r)
				return
			}
		}

		h := w.Header()
		h.Set("Content-Encoding", enc)
		if ct := precompressedContentType(base); ct != "" {
			h.Set("Content-Type", ct)
		}
		addVary(h, "Accept-Encoding")
		// The name drives ServeContent's Content-Type sniffing when unset, so
		// pass the original asset name (not the `.br`/`.gz` sibling).
		http.ServeContent(w, r, filepath.Base(base), fi.ModTime(), f)
	})
}

// precompressedBase maps a URL path to a file under root, rejecting traversal.
// The root and any directory path target their index.html.
func precompressedBase(root, urlPath string) (string, bool) {
	if isInternalOutputPath(urlPath) || isHiddenPath(urlPath) {
		return "", false
	}
	clean := path.Clean("/" + urlPath)
	if clean == "/" {
		return filepath.Join(root, "index.html"), true
	}
	full := filepath.Join(root, filepath.FromSlash(clean))
	rel, err := filepath.Rel(root, full)
	if err != nil || rel == ".." || strings.HasPrefix(rel, ".."+string(filepath.Separator)) {
		return "", false
	}
	if fi, err := os.Stat(full); err == nil && fi.IsDir() {
		// /dir without a trailing slash is the file server's canonical redirect
		// to /dir/; do not answer it with the sibling body.
		if !strings.HasSuffix(urlPath, "/") {
			return "", false
		}
		return filepath.Join(full, "index.html"), true
	}
	return full, true
}

// precompressedRel is precompressedBase against the index: the slash path of
// the asset (or of a folder's index.html) relative to the root.
func (x *outIndex) precompressedRel(urlPath string) (string, bool) {
	if isInternalOutputPath(urlPath) || isHiddenPath(urlPath) {
		return "", false
	}
	rel := cleanRel(urlPath)
	if x.isDir(rel) {
		if !strings.HasSuffix(urlPath, "/") {
			return "", false
		}
		return relJoin(rel, "index.html"), true
	}
	return rel, true
}

// pickPrecompressed returns the preferred precompressed sibling of base that the
// client accepts (brotli before gzip).
func pickPrecompressed(base string, wantBr, wantGz bool) (enc, file string, ok bool) {
	if wantBr && isRegularFile(base+".br") {
		return "br", base, true
	}
	if wantGz && isRegularFile(base+".gz") {
		return "gzip", base, true
	}
	return "", "", false
}

func precompressedSuffix(enc string) string {
	if enc == "br" {
		return ".br"
	}
	return ".gz"
}

func isRegularFile(p string) bool {
	fi, err := os.Stat(p)
	return err == nil && !fi.IsDir()
}

// precompressedContentType returns a charset-qualified Content-Type for the
// asset kinds precompression produces, so the type is correct even where the
// platform mime table lacks an entry. Empty means "let ServeContent sniff".
func precompressedContentType(p string) string {
	switch strings.ToLower(filepathExt(p)) {
	case ".html", ".htm":
		return "text/html; charset=utf-8"
	case ".css":
		return "text/css; charset=utf-8"
	case ".js", ".mjs", ".cjs":
		return "text/javascript; charset=utf-8"
	case ".json", ".map", ".webmanifest":
		return "application/json; charset=utf-8"
	case ".svg":
		return "image/svg+xml"
	case ".xml", ".rss", ".atom":
		return "application/xml; charset=utf-8"
	case ".txt":
		return "text/plain; charset=utf-8"
	default:
		return ""
	}
}

// isHiddenName reports whether a single file name is a dotfile that must not be
// published. ".well-known" is the one allowed exception (ACME, app links).
func isHiddenName(name string) bool {
	return strings.HasPrefix(name, ".") && name != ".well-known" && name != "." && name != ".."
}

// isHiddenPath reports whether any segment of a URL path (decoded, slash or
// backslash separated) is a dotfile name.
func isHiddenPath(urlPath string) bool {
	if decoded, err := url.PathUnescape(urlPath); err == nil {
		urlPath = decoded
	}
	for _, seg := range strings.FieldsFunc(urlPath, func(r rune) bool { return r == '/' || r == '\\' }) {
		if isHiddenName(seg) {
			return true
		}
	}
	return false
}

// hardenedDir is the http.FileSystem behind the static file server. It never
// lists directories (a directory without index.html is not found) and refuses
// dotfiles and Krate's server-only output, so even a stale or hand-copied file
// in the output directory is not reachable.
type hardenedDir struct{ dir http.Dir }

func (h hardenedDir) Open(name string) (http.File, error) {
	if isInternalOutputPath(name) || isHiddenPath(name) {
		return nil, os.ErrNotExist
	}
	f, err := h.dir.Open(name)
	if err != nil {
		return nil, err
	}
	fi, err := f.Stat()
	if err != nil {
		_ = f.Close()
		return nil, err
	}
	if fi.IsDir() {
		idx, err := h.dir.Open(path.Join(name, "index.html"))
		if err != nil {
			_ = f.Close()
			return nil, os.ErrNotExist
		}
		_ = idx.Close()
	}
	return f, nil
}

// devProxyMiddleware forwards configured path prefixes to a backend during dev
// (config `devServer.proxy`). Longest prefix wins; unmatched requests fall
// through to the normal dev handler.
func devProxyMiddleware(proxy map[string]string, next http.Handler) http.Handler {
	if len(proxy) == 0 {
		return next
	}
	type rule struct {
		prefix  string
		handler http.Handler
	}
	var rules []rule
	for prefix, target := range proxy {
		u, err := url.Parse(target)
		if err != nil || u.Host == "" {
			continue
		}
		p := "/" + strings.Trim(prefix, "/")
		if p == "/" {
			p = ""
		}
		rules = append(rules, rule{p, newForwardingProxy(u, nil)})
	}
	sort.Slice(rules, func(i, j int) bool { return len(rules[i].prefix) > len(rules[j].prefix) })
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		for _, rt := range rules {
			if rt.prefix == "" || r.URL.Path == rt.prefix || strings.HasPrefix(r.URL.Path, rt.prefix+"/") {
				rt.handler.ServeHTTP(w, r)
				return
			}
		}
		next.ServeHTTP(w, r)
	})
}

// streaming helpers

// hashedAssetRe matches content-hashed asset filenames: a `.<hash>.` segment
// before the extension (e.g. index.abc123.js, styles.abc123.css) or a
// `-<hash>.<ext>` suffix (e.g. logo-abc123.png). The build emits these names,
// so a one-year immutable cache is safe.
var hashedAssetRe = regexp.MustCompile(`\.[0-9a-z]{6,}\.[a-z0-9]+$|-[0-9a-z]{6,}\.[a-z0-9]+$`)

// staticCacheControl returns the cache policy for a static file. Only files the
// build itself content-hashed (the manifest's hashedAssets set) are immutable;
// a user file that merely looks hashed (team-leader.png, app.bundle.js) is
// revalidated. In dev, everything else must not be stored at all: a same-second
// rebuild can otherwise revalidate to the old document (and its old stylesheet
// hash) because Last-Modified has one-second precision.
func staticCacheControl(urlPath string, dev bool, hashed map[string]bool) string {
	if hashed[urlPath] {
		return immutableCacheControl
	}
	if dev {
		return "no-store"
	}
	return "no-cache"
}

// collectHashedAssets lists the content-hashed files under outDir that the
// build emitted, as URL paths. userFiles (slash paths relative to outDir copied
// from public/) are excluded even when their name has a hash-like segment.
func collectHashedAssets(outDir string, userFiles map[string]bool) []string {
	var out []string
	_ = filepath.WalkDir(outDir, func(p string, d fs.DirEntry, err error) error {
		if err != nil {
			return nil
		}
		if d.IsDir() {
			if isUnderKrateDir(outDir, p) {
				return filepath.SkipDir
			}
			return nil
		}
		rel, err := filepath.Rel(outDir, p)
		if err != nil {
			return nil
		}
		rel = filepath.ToSlash(rel)
		if userFiles[rel] || userFiles[strings.TrimSuffix(rel, ".map")] {
			return nil
		}
		if isHashedAsset("/" + rel) {
			out = append(out, "/"+rel)
		}
		return nil
	})
	sort.Strings(out)
	return out
}

// loadHashedAssets reads the manifest's hashedAssets set, the same list the
// deploy adapters use for their immutable cache rules. A missing manifest
// yields an empty set (nothing is immutable), never a guess from file names.
func loadHashedAssets(outDir string) map[string]bool {
	set := map[string]bool{}
	for _, p := range deploy.LoadHashedAssets(outDir) {
		set[p] = true
	}
	return set
}

func isHashedAsset(urlPath string) bool {
	p := urlPath
	if i := strings.IndexByte(p, '?'); i >= 0 {
		p = p[:i]
	}
	if i := strings.IndexByte(p, '#'); i >= 0 {
		p = p[:i]
	}
	// A source map describes a content-hashed asset (index.<hash>.js.map), so
	// cache it under the same policy as its subject.
	p = strings.TrimSuffix(p, ".map")
	switch strings.ToLower(filepathExt(p)) {
	case ".css", ".js", ".mjs", ".woff2", ".woff", ".png", ".jpg", ".jpeg",
		".gif", ".webp", ".avif", ".svg", ".ico", ".wasm":
		return hashedAssetRe.MatchString(p)
	}
	return false
}

func filepathExt(p string) string {
	for i := len(p) - 1; i >= 0; i-- {
		if p[i] == '.' {
			return p[i:]
		}
		if p[i] == '/' {
			return ""
		}
	}
	return ""
}

// setStreamingDeadline extends the write deadline for long-lived SSE/streaming
// responses.
func setStreamingDeadline(w http.ResponseWriter, d time.Duration) {
	rc := http.NewResponseController(w)
	_ = rc.SetWriteDeadline(time.Now().Add(d))
}

// readBodyLimited reads the request body. Callers must have wrapped r.Body with
// http.MaxBytesReader (the /api/ handler does) so this is bounded and returns an
// error on overflow instead of truncating silently.
func readBodyLimited(r *http.Request) ([]byte, error) {
	return io.ReadAll(r.Body)
}

// addVary adds a field to Vary unless a Vary header already names it: the
// precompressed-file handler and the gzip writer both vary on Accept-Encoding,
// and a response once carried the field twice.
func addVary(h http.Header, field string) {
	for _, v := range h.Values("Vary") {
		for _, f := range strings.Split(v, ",") {
			if strings.EqualFold(strings.TrimSpace(f), field) {
				return
			}
		}
	}
	h.Add("Vary", field)
}
