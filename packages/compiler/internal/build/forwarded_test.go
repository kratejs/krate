package build

import (
	"encoding/json"
	"io"
	"net/http"
	"net/http/httptest"
	"net/url"
	"path/filepath"
	"strings"
	"testing"
)

// The sidecar proxies pass the X-Forwarded-* headers forwardedHeadersMiddleware
// wrote as they are. A Director-based proxy appended the peer to
// X-Forwarded-For a second time, so behind one trusted proxy a sidecar handler
// saw "<client>, <proxy>, <proxy>" and, counting one hop from the right, took
// the proxy for the client.
func TestForwardingProxyPassesForwardedForOnce(t *testing.T) {
	t.Parallel()
	var got http.Header
	var gotHost, gotURI string
	backend := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		got = r.Header.Clone()
		gotHost = r.Host
		gotURI = r.URL.RequestURI()
	}))
	t.Cleanup(backend.Close)
	target, _ := url.Parse(backend.URL + "/base")
	cases := []struct {
		name  string
		trust bool
		want  string
	}{
		{"trusted proxy", true, "203.0.113.7, 10.0.0.2"},
		{"no trusted proxy", false, "10.0.0.2"},
	}
	for _, c := range cases {
		h := forwardedHeadersMiddleware(c.trust, 1, newForwardingProxy(target, nil))
		r := httptest.NewRequest("GET", "http://app.example/api/x?y=1", nil)
		r.RemoteAddr = "10.0.0.2:4000"
		r.Header.Set("X-Forwarded-For", "203.0.113.7")
		r.Header.Set("X-Forwarded-Proto", "https")
		h.ServeHTTP(httptest.NewRecorder(), r)
		if v := strings.Join(got.Values("X-Forwarded-For"), ", "); v != c.want {
			t.Errorf("%s: the sidecar saw X-Forwarded-For %q, want %q", c.name, v, c.want)
		}
		if gotHost != "app.example" || gotURI != "/base/api/x?y=1" {
			t.Errorf("%s: forwarded to host %q, %q; want app.example, /base/api/x?y=1", c.name, gotHost, gotURI)
		}
		if c.trust && got.Get("X-Forwarded-Proto") != "https" {
			t.Errorf("%s: X-Forwarded-Proto %q did not pass on", c.name, got.Get("X-Forwarded-Proto"))
		}
		if !c.trust && (got.Get("X-Forwarded-Host") != "app.example" || got.Get("X-Forwarded-Proto") != "http") {
			t.Errorf("%s: X-Forwarded-Host/Proto %q/%q, want the ones the server set", c.name, got.Get("X-Forwarded-Host"), got.Get("X-Forwarded-Proto"))
		}
	}
}

// A Node API route and a request-time page behind one trusted proxy see the
// client's chain with the proxy appended once, so the entry one hop from the
// right is the client.
func TestNodeHandlersSeeForwardedForOnceBehindATrustedProxy(t *testing.T) {
	t.Parallel()
	b, root := scProject(t, map[string]string{
		"package.json":  `{"type":"module"}`,
		"src/api/ip.ts": `export function GET(req: Request) { return Response.json({ xff: req.headers.get("x-forwarded-for") }); }`,
		"src/pages/index.tsx": `import { headers } from "@krate/runtime/server";
export default async function Home() {
  const xff = (await headers()).get("x-forwarded-for");
  return <main><p id="xff">{xff}</p></main>;
}`,
	})
	b.Cfg.SSR.APIRuntime = "node"
	b.Cfg.Server.TrustProxy = true
	b.Cfg.Server.TrustedProxies = 1
	if err := linkRuntimePackage(t, filepath.Join(root, "node_modules", "@krate")); err != nil {
		t.Fatal(err)
	}
	logs := builderStderr(b)
	if err := b.BuildAll(); err != nil {
		t.Fatalf("BuildAll: %v\n%s", err, logs())
	}
	base, err := startKrateServer(t, root, b.Cfg)
	if err != nil {
		t.Fatal(err)
	}
	get := func(path string) string {
		t.Helper()
		req, _ := http.NewRequest("GET", base+path, nil)
		// What the proxy in front sent: the visitor's address.
		req.Header.Set("X-Forwarded-For", "198.51.100.9")
		res, err := http.DefaultClient.Do(req)
		if err != nil {
			t.Fatal(err)
		}
		defer res.Body.Close()
		body, _ := io.ReadAll(res.Body)
		if res.StatusCode != 200 {
			t.Fatalf("GET %s: %d %s", path, res.StatusCode, body)
		}
		return string(body)
	}
	var api struct{ XFF string }
	if err := json.Unmarshal([]byte(get("/api/ip")), &api); err != nil {
		t.Fatal(err)
	}
	// The test connects from loopback: that is the proxy's address here.
	if api.XFF != "198.51.100.9, 127.0.0.1" {
		t.Errorf("the Node API route saw X-Forwarded-For %q, want %q", api.XFF, "198.51.100.9, 127.0.0.1")
	}
	if page := get("/"); !strings.Contains(page, ">198.51.100.9, 127.0.0.1<") {
		t.Errorf("the page saw another X-Forwarded-For:\n%s", page)
	}
}
