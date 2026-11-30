package build

import (
	"strings"
	"testing"
)

// TestServeStaticPageAtAPIPath serves a static page built from
// src/pages/api.tsx at /api/ when the app has no API routes, instead of
// answering 502 from an API sidecar that does not exist.
func TestServeStaticPageAtAPIPath(t *testing.T) {
	if !canStopInProcessServer {
		t.Skip("in-process server needs a unix host")
	}
	b, root := scProject(t, map[string]string{
		"src/pages/index.tsx": `export default function Home() { return <main>home</main>; }`,
		"src/pages/api.tsx":   `export default function APIReference() { return <main id="ref">API reference page</main>; }`,
	})
	if out, err := captureBuild(b); err != nil {
		t.Fatalf("BuildAll: %v\n%s", err, out)
	}
	base, err := startKrateServer(t, root, b.Cfg)
	if err != nil {
		t.Fatalf("serve: %v", err)
	}
	status, _, html := getBody(t, base+"/api/")
	if status != 200 || !strings.Contains(html, "API reference page") {
		t.Errorf("GET /api/ = %d, want the static page:\n%.600s", status, html)
	}
	if status, _, _ := getBody(t, base+"/api/missing"); status != 404 {
		t.Errorf("GET /api/missing = %d, want 404", status)
	}
}

// TestServeStaticPageAtAPIPathWithRoutes serves the /api/ page next to real
// API routes: the routes keep answering, and a path no route owns falls to
// the page only when a page was built there.
func TestServeStaticPageAtAPIPathWithRoutes(t *testing.T) {
	if !canStopInProcessServer {
		t.Skip("in-process server needs a unix host")
	}
	b, root := scProject(t, map[string]string{
		"src/pages/index.tsx": `export default function Home() { return <main>home</main>; }`,
		"src/pages/api.tsx":   `export default function APIReference() { return <main id="ref">API reference page</main>; }`,
		"src/api/hello.ts":    `export function GET() { return Response.json({ hello: 1 }); }`,
	})
	if out, err := captureBuild(b); err != nil {
		t.Fatalf("BuildAll: %v\n%s", err, out)
	}
	base, err := startKrateServer(t, root, b.Cfg)
	if err != nil {
		t.Fatalf("serve: %v", err)
	}
	if status, _, html := getBody(t, base+"/api/"); status != 200 || !strings.Contains(html, "API reference page") {
		t.Errorf("GET /api/ = %d, want the static page:\n%.600s", status, html)
	}
	if status, _, body := getBody(t, base+"/api/hello"); status != 200 || !strings.Contains(body, `"hello":1`) {
		t.Errorf("GET /api/hello = %d %q, want the API route", status, body)
	}
	if status, _, body := getBody(t, base+"/api/missing"); status != 404 || strings.Contains(body, "API reference page") {
		t.Errorf("GET /api/missing = %d, want the API 404:\n%.300s", status, body)
	}
}
