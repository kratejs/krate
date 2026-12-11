package build

import (
	"encoding/json"
	"testing"

	"github.com/kratejs/krate/packages/compiler/internal/config"
)

func devBootstrap(t *testing.T, b *Builder) map[string]interface{} {
	t.Helper()
	var got map[string]interface{}
	if err := json.Unmarshal([]byte(b.devBootstrapJSON(nil)), &got); err != nil {
		t.Fatal(err)
	}
	return got
}

func TestDevBootstrapStandaloneHasNoServerEndpoints(t *testing.T) {
	t.Parallel()
	cfg := config.Default()
	b := New(t.TempDir(), cfg)
	b.DevMode = true
	b.StandaloneDev = true
	got := devBootstrap(t, b)
	if got["standalone"] != true {
		t.Errorf("standalone = %v, want true", got["standalone"])
	}
	for _, k := range []string{"sse", "errors", "open"} {
		if v, ok := got[k]; !ok || v != "" {
			t.Errorf("%s = %v (present %v), want an empty string", k, v, ok)
		}
	}
	if _, ok := got["api"]; ok {
		t.Error("a standalone build must not name the dev API")
	}
}

func TestDevBootstrapServerBuildKeepsEndpoints(t *testing.T) {
	t.Parallel()
	b := New(t.TempDir(), config.Default())
	b.DevMode = true
	got := devBootstrap(t, b)
	if _, ok := got["standalone"]; ok {
		t.Error("a dev server build must not be marked standalone")
	}
	if got["sse"] != "/__krate/hotreload" || got["api"] == "" || got["open"] != "/__krate/open" {
		t.Errorf("endpoints missing: %v", got)
	}
}
