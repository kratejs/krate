package build

import (
	"fmt"
	"os/exec"
	"sort"
	"strings"

	"github.com/kratejs/krate/packages/compiler/internal/diag"
)

// deployTargetUsesKrateServe reports whether target runs API routes through
// krate serve / krate start, where the embedded QuickJS vs sidecar choice
// applies. Unset (the default self-hosted build) and "docker" (whose generated
// Dockerfile runs krate start) do; serverless adapters ("vercel", "netlify",
// "cloudflare") and "node" bundle the portable JS server instead, and
// "gh-pages" is static-only.
func deployTargetUsesKrateServe(target string) bool {
	switch strings.ToLower(strings.TrimSpace(target)) {
	case "", "docker":
		return true
	default:
		return false
	}
}

// hasNodeOrBun reports whether node or bun is available on PATH.
func hasNodeOrBun(look func(string) (string, error)) bool {
	if look == nil {
		look = exec.LookPath
	}
	for _, name := range []string{"node", "bun"} {
		if _, err := look(name); err == nil {
			return true
		}
	}
	return false
}

// embeddedAPIRuntimeHint returns the one-time KR7161 warning when a production
// build targeting docker or tuning server worker concurrency leaves JS/TS API
// routes on the default embedded runtime while Node or Bun is available.
func (b *Builder) embeddedAPIRuntimeHint(bySource map[string]apiRouteMeta) (diag.Diagnostic, bool) {
	if b.DevMode || b.Cfg == nil {
		return diag.Diagnostic{}, false
	}
	if strings.TrimSpace(b.Cfg.SSR.APIRuntime) != "" {
		return diag.Diagnostic{}, false
	}
	if strings.EqualFold(strings.TrimSpace(b.Cfg.Output), "static") || !deployTargetUsesKrateServe(b.Cfg.Deploy.Target) {
		return diag.Diagnostic{}, false
	}
	// Do not warn on plain builds with default settings (e.g. small or
	// hello-world apps); only emit when packaging a Docker image or tuning
	// API/Node worker concurrency.
	dockerTarget := strings.EqualFold(strings.TrimSpace(b.Cfg.Deploy.Target), "docker")
	tunedWorkers := b.Cfg.SSR.APIWorkers > 1 || b.Cfg.SSR.NodeWorkers > 1
	if !dockerTarget && !tunedWorkers {
		return diag.Diagnostic{}, false
	}
	var embedded []string
	for src, meta := range bySource {
		if !meta.NodeOnly {
			embedded = append(embedded, b.relPath(src))
		}
	}
	if len(embedded) == 0 {
		return diag.Diagnostic{}, false
	}
	if !hasNodeOrBun(b.lookPath) {
		return diag.Diagnostic{}, false
	}
	sort.Strings(embedded)
	example := embedded[0]
	var msg string
	if len(embedded) == 1 {
		msg = fmt.Sprintf("1 API route (%s) runs on the embedded runtime, which serves one request at a time by default", example)
	} else {
		msg = fmt.Sprintf("%d API routes (e.g. %s) run on the embedded runtime, which serves one request at a time by default", len(embedded), example)
	}
	// A build-wide note, so no file location: the route is named in the
	// message instead, and other warnings for that file keep their own count.
	return diag.Diagnostic{
		Severity: diag.SeverityWarning,
		Code:     diag.CodeAPIRuntimeEmbeddedDefault,
		Message:  msg,
		Hint:     `for higher throughput set ssr.apiRuntime: "node" (or "bun") in krate.config.ts when the server has Node; set ssr.apiRuntime: "quickjs" to keep the embedded runtime and silence this`,
	}, true
}

// hintEmbeddedAPIRuntime emits the KR7161 warning at most once per builder.
func (b *Builder) hintEmbeddedAPIRuntime(bySource map[string]apiRouteMeta) {
	d, ok := b.embeddedAPIRuntimeHint(bySource)
	if !ok {
		return
	}
	if b.apiRuntimeHinted.Swap(true) {
		return
	}
	b.printWarningsOnce([]diag.Diagnostic{d})
}
