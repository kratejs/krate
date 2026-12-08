package build

import (
	"encoding/json"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"

	"github.com/kratejs/krate/packages/compiler/internal/config"
)

// TestFlashCookieInBrowser posts a form with and without JavaScript to an action
// that returns the typed values: the krate_flash cookie is HttpOnly and does not
// carry them, the no-JS page shows the result, and the hydrated form starts from
// the state the server put in the page.
func TestFlashCookieInBrowser(t *testing.T) {
	t.Parallel()
	browser := strings.ToLower(strings.TrimSpace(os.Getenv("KRATE_BROWSER")))
	if browser == "" {
		t.Skip("set KRATE_BROWSER=chromium|firefox|webkit to run the flash cookie e2e")
	}
	if !canStopInProcessServer {
		t.Skip("the in-process server needs a unix host")
	}
	ensureRuntimeDist(t)
	if _, err := exec.LookPath("node"); err != nil {
		requireE2E(t, "node is not installed")
	}
	if err := exec.Command("node", "-e", "require.resolve('playwright')").Run(); err != nil {
		requireE2E(t, "playwright is not installed (run pnpm install)")
	}
	root := t.TempDir()
	if err := copyTree(t, filepath.Join("testdata", "flash_cookie"), root); err != nil {
		t.Fatal(err)
	}
	if err := linkRuntimePackage(t, filepath.Join(root, "node_modules", "@krate")); err != nil {
		t.Fatal(err)
	}
	withPreact(t, root)
	if err := os.MkdirAll(filepath.Join(root, "packages"), 0755); err != nil {
		t.Fatal(err)
	}
	if err := linkRuntimePackage(t, filepath.Join(root, "packages")); err != nil {
		t.Fatal(err)
	}
	cfg := config.Default()
	cfg.PagesDir = filepath.Join(root, "src", "pages")
	cfg.OutDir = filepath.Join(root, "dist")
	if err := New(root, cfg).BuildAll(); err != nil {
		t.Fatalf("BuildAll: %v", err)
	}
	base, err := startKrateServer(t, root, cfg)
	if err != nil {
		t.Fatalf("serve: %v", err)
	}
	script, err := filepath.Abs(filepath.Join("testdata", "flash_cookie.mjs"))
	if err != nil {
		t.Fatal(err)
	}
	out, err := exec.Command("node", script, base, browser).CombinedOutput()
	if err != nil {
		if strings.Contains(string(out), "Executable doesn't exist") || strings.Contains(string(out), "Cannot find module") {
			requireE2E(t, "browser unavailable: %s", out)
		}
		t.Fatalf("flash cookie e2e failed: %v\n%s", err, out)
	}
	lines := strings.Split(strings.TrimSpace(string(out)), "\n")
	var r struct {
		SetCookie        []string `json:"setCookie"`
		CookieHasSecret  bool     `json:"cookieHasSecret"`
		NoJsText         string   `json:"noJsText"`
		NoticeShown      bool     `json:"noticeShown"`
		NoJsPassInNotice bool     `json:"noJsPassInNotice"`
		JarAfter         []string `json:"jarAfter"`
		JsReadable       string   `json:"jsReadable"`
		JarHasFlash      bool     `json:"jarHasFlash"`
		Hydrated         struct {
			Error       string `json:"error"`
			Name        string `json:"name"`
			NoticeLeft  int    `json:"noticeLeft"`
			CookieAfter string `json:"cookieAfter"`
		} `json:"hydrated"`
		JarCleared bool     `json:"jarCleared"`
		Errors     []string `json:"errors"`
	}
	if err := json.Unmarshal([]byte(lines[len(lines)-1]), &r); err != nil {
		t.Fatalf("bad output: %v\n%s", err, out)
	}
	t.Logf("%s", lines[len(lines)-1])
	attrs := strings.Join(r.SetCookie, ";")
	if !strings.Contains(attrs, "HttpOnly") || !strings.Contains(attrs, "SameSite=Lax") || !strings.Contains(attrs, "Max-Age=60") {
		t.Errorf("flash cookie attributes = %v", r.SetCookie)
	}
	if r.CookieHasSecret {
		t.Error("the flash cookie carries the typed password")
	}
	if r.NoJsText != "Wrong name or password" || !r.NoticeShown {
		t.Errorf("no-JS page: error %q, notice %v", r.NoJsText, r.NoticeShown)
	}
	if r.NoJsPassInNotice {
		t.Error("the typed password was rendered into the notice")
	}
	if strings.Contains(r.JsReadable, "krate_flash") || !r.JarHasFlash {
		t.Errorf("script-readable cookies %q, HttpOnly flash in jar: %v", r.JsReadable, r.JarHasFlash)
	}
	if r.Hydrated.Error != "Wrong name or password" || r.Hydrated.Name != "ada" || r.Hydrated.NoticeLeft != 0 || strings.Contains(r.Hydrated.CookieAfter, "krate_flash") {
		t.Errorf("hydrated form = %+v", r.Hydrated)
	}
	if !r.JarCleared {
		t.Error("the flash cookie was not consumed by the page")
	}
	if len(r.Errors) != 0 {
		t.Errorf("page errors: %v", r.Errors)
	}
	for _, n := range r.JarAfter {
		if n == "krate_flash" {
			t.Error("the no-JS page left the flash cookie behind")
		}
	}
}
