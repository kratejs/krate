package build

import (
	"bytes"
	"errors"
	"path/filepath"
	"strings"
	"testing"

	"github.com/kratejs/krate/packages/compiler/internal/config"
	"github.com/kratejs/krate/packages/compiler/internal/diag"
)

func fakeLookPath(bins ...string) func(string) (string, error) {
	have := make(map[string]bool, len(bins))
	for _, b := range bins {
		have[b] = true
	}
	return func(name string) (string, error) {
		if have[name] {
			return "/usr/bin/" + name, nil
		}
		return "", errors.New("not found")
	}
}

func TestEmbeddedAPIRuntimeHintConditions(t *testing.T) {
	t.Parallel()
	root := t.TempDir()
	hello := filepath.Join(root, "src", "api", "hello.ts")
	users := filepath.Join(root, "src", "api", "users.ts")
	nodeOnly := filepath.Join(root, "src", "api", "hash.ts")

	newBuilder := func(edit func(*Builder)) *Builder {
		cfg := config.Default()
		cfg.OutDir = filepath.Join(root, "dist")
		cfg.Deploy.Target = "docker"
		b := New(root, cfg)
		b.lookPath = fakeLookPath("node")
		if edit != nil {
			edit(b)
		}
		return b
	}

	oneEmbedded := map[string]apiRouteMeta{
		hello: {File: "hello.js"},
	}

	t.Run("unset apiRuntime emits hint for one embedded route", func(t *testing.T) {
		b := newBuilder(nil)
		d, ok := b.embeddedAPIRuntimeHint(oneEmbedded)
		if !ok {
			t.Fatal("expected hint, got none")
		}
		if d.Code != diag.CodeAPIRuntimeEmbeddedDefault {
			t.Errorf("code = %q, want %q", d.Code, diag.CodeAPIRuntimeEmbeddedDefault)
		}
		if d.Severity != diag.SeverityWarning {
			t.Errorf("severity = %q, want warning", d.Severity)
		}
		if d.File != "" {
			t.Errorf("file = %q, want none (build-wide note)", d.File)
		}
		if !strings.Contains(d.Message, "1 API route (src/api/hello.ts)") {
			t.Errorf("unexpected message: %s", d.Message)
		}
		for _, want := range []string{`ssr.apiRuntime: "node"`, `"bun"`, `ssr.apiRuntime: "quickjs"`} {
			if !strings.Contains(d.Hint, want) {
				t.Errorf("hint missing %q: %s", want, d.Hint)
			}
		}
	})

	t.Run("multiple routes counts only embedded and names sorted example", func(t *testing.T) {
		b := newBuilder(nil)
		d, ok := b.embeddedAPIRuntimeHint(map[string]apiRouteMeta{
			users:    {File: "users.js"},
			hello:    {File: "hello.js"},
			nodeOnly: {File: "hash.js", NodeOnly: true},
		})
		if !ok {
			t.Fatal("expected hint, got none")
		}
		if !strings.Contains(d.Message, "2 API routes (e.g. src/api/hello.ts)") {
			t.Errorf("unexpected message: %s", d.Message)
		}
	})

	for _, rt := range []string{"quickjs", "QUICKJS", "node", "bun", "deno", "scriptc"} {
		t.Run("explicit apiRuntime "+rt+" suppresses hint", func(t *testing.T) {
			b := newBuilder(func(b *Builder) { b.Cfg.SSR.APIRuntime = rt })
			if d, ok := b.embeddedAPIRuntimeHint(oneEmbedded); ok {
				t.Errorf("expected no hint for apiRuntime=%q, got %+v", rt, d)
			}
		})
	}

	t.Run("all routes node-only suppresses hint", func(t *testing.T) {
		b := newBuilder(nil)
		if d, ok := b.embeddedAPIRuntimeHint(map[string]apiRouteMeta{
			nodeOnly: {File: "hash.js", NodeOnly: true},
		}); ok {
			t.Errorf("expected no hint when all routes are Node-only, got %+v", d)
		}
	})

	t.Run("no node or bun on PATH suppresses hint", func(t *testing.T) {
		b := newBuilder(func(b *Builder) { b.lookPath = fakeLookPath() })
		if d, ok := b.embeddedAPIRuntimeHint(oneEmbedded); ok {
			t.Errorf("expected no hint without node or bun, got %+v", d)
		}
	})

	t.Run("bun on PATH without node still emits hint", func(t *testing.T) {
		b := newBuilder(func(b *Builder) { b.lookPath = fakeLookPath("bun") })
		if _, ok := b.embeddedAPIRuntimeHint(oneEmbedded); !ok {
			t.Error("expected hint when bun is on PATH")
		}
	})

	t.Run("dev mode suppresses hint", func(t *testing.T) {
		b := newBuilder(func(b *Builder) { b.DevMode = true })
		if d, ok := b.embeddedAPIRuntimeHint(oneEmbedded); ok {
			t.Errorf("expected no hint in dev mode, got %+v", d)
		}
	})

	t.Run("plain build with default target and single worker suppresses hint", func(t *testing.T) {
		b := newBuilder(func(b *Builder) { b.Cfg.Deploy.Target = "" })
		if d, ok := b.embeddedAPIRuntimeHint(oneEmbedded); ok {
			t.Errorf("expected no hint on plain build with default settings, got %+v", d)
		}
	})

	t.Run("tuned apiWorkers or nodeWorkers emits hint on default target", func(t *testing.T) {
		b := newBuilder(func(b *Builder) {
			b.Cfg.Deploy.Target = ""
			b.Cfg.SSR.APIWorkers = 4
		})
		if _, ok := b.embeddedAPIRuntimeHint(oneEmbedded); !ok {
			t.Error("expected hint when apiWorkers > 1")
		}
		b2 := newBuilder(func(b *Builder) {
			b.Cfg.Deploy.Target = ""
			b.Cfg.SSR.NodeWorkers = 4
		})
		if _, ok := b2.embeddedAPIRuntimeHint(oneEmbedded); !ok {
			t.Error("expected hint when nodeWorkers > 1")
		}
	})

	for _, target := range []string{"docker", "DOCKER"} {
		t.Run("deploy target "+target+" emits hint", func(t *testing.T) {
			b := newBuilder(func(b *Builder) { b.Cfg.Deploy.Target = target })
			if _, ok := b.embeddedAPIRuntimeHint(oneEmbedded); !ok {
				t.Errorf("expected hint for deploy.target=%q", target)
			}
		})
	}

	for _, target := range []string{"vercel", "netlify", "cloudflare", "node", "gh-pages"} {
		t.Run("deploy target "+target+" suppresses hint", func(t *testing.T) {
			b := newBuilder(func(b *Builder) { b.Cfg.Deploy.Target = target })
			if d, ok := b.embeddedAPIRuntimeHint(oneEmbedded); ok {
				t.Errorf("expected no hint for deploy.target=%q, got %+v", target, d)
			}
		})
	}

	t.Run("static output suppresses hint", func(t *testing.T) {
		b := newBuilder(func(b *Builder) { b.Cfg.Output = "static" })
		if d, ok := b.embeddedAPIRuntimeHint(oneEmbedded); ok {
			t.Errorf("expected no hint for output=static, got %+v", d)
		}
	})
}

func TestCompileAPIRoutesEmbeddedHint(t *testing.T) {
	t.Run("emits once to stderr and not stdout for docker target", func(t *testing.T) {
		b, root := compatProject(t, map[string]string{
			"src/api/a.ts": `export function GET() { return Response.json({ ok: true }); }`,
			"src/api/b.ts": `export function GET() { return Response.json({ ok: true }); }`,
			"src/api/c.ts": `export const runtime = "nodejs";
export function GET() { return Response.json({ ok: true }); }`,
		}, func(c *config.Config) { c.Deploy.Target = "docker" })
		b.lookPath = fakeLookPath("node")
		var stderr bytes.Buffer
		b.SetStderr(&stderr)
		stdout := captureProgress(t)

		if err := compileRoutes(t, b, root, "src/api/a.ts", "src/api/b.ts", "src/api/c.ts"); err != nil {
			t.Fatal(err)
		}
		// Calling CompileAPIRoutes a second time on the same Builder must not repeat the hint.
		if err := compileRoutes(t, b, root, "src/api/a.ts"); err != nil {
			t.Fatal(err)
		}
		got := stderr.String()
		if n := strings.Count(got, "[KR7161]"); n != 1 {
			t.Fatalf("expected KR7161 once on stderr, got %d:\n%s", n, got)
		}
		if !strings.Contains(got, "2 API routes (e.g. src/api/a.ts)") {
			t.Errorf("expected count of 2 embedded routes in stderr:\n%s", got)
		}
		if strings.Contains(stdout.String(), "KR7161") {
			t.Errorf("hint must not be written to stdout:\n%s", stdout.String())
		}
	})

	t.Run("auto-moved and nodejs routes produce no hint", func(t *testing.T) {
		b, root := compatProject(t, map[string]string{
			"src/api/buf.ts": `export function GET() { return Response.json({ b: Buffer.from("x").length }); }`,
			"src/api/nd.ts":  `export const runtime = "nodejs"; export function GET() { return Response.json({ ok: true }); }`,
		}, nil)
		b.lookPath = fakeLookPath("node")
		var stderr bytes.Buffer
		b.SetStderr(&stderr)
		captureProgress(t)

		if err := compileRoutes(t, b, root, "src/api/buf.ts", "src/api/nd.ts"); err != nil {
			t.Fatal(err)
		}
		if strings.Contains(stderr.String(), "KR7161") {
			t.Errorf("unexpected KR7161 when every route is Node-only:\n%s", stderr.String())
		}
	})

	t.Run("plain hello-world build produces no hint", func(t *testing.T) {
		b, root := compatProject(t, map[string]string{
			"src/api/hello.ts": `export function GET() { return Response.json({ ok: true }); }`,
		}, nil)
		b.lookPath = fakeLookPath("node")
		var stderr bytes.Buffer
		b.SetStderr(&stderr)
		captureProgress(t)

		if err := compileRoutes(t, b, root, "src/api/hello.ts"); err != nil {
			t.Fatal(err)
		}
		if strings.Contains(stderr.String(), "KR7161") {
			t.Errorf("unexpected KR7161 on plain hello-world build:\n%s", stderr.String())
		}
	})

	t.Run("explicit quickjs produces no hint", func(t *testing.T) {
		b, root := compatProject(t, map[string]string{
			"src/api/hello.ts": `export function GET() { return Response.json({ ok: true }); }`,
		}, func(c *config.Config) {
			c.Deploy.Target = "docker"
			c.SSR.APIRuntime = "quickjs"
		})
		b.lookPath = fakeLookPath("node")
		var stderr bytes.Buffer
		b.SetStderr(&stderr)
		captureProgress(t)

		if err := compileRoutes(t, b, root, "src/api/hello.ts"); err != nil {
			t.Fatal(err)
		}
		if strings.Contains(stderr.String(), "KR7161") {
			t.Errorf("unexpected KR7161 with explicit quickjs:\n%s", stderr.String())
		}
	})
}
