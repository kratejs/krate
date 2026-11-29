package mcp

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/kratejs/krate/packages/compiler/internal/config"
)

func TestConfigReloadsAfterTheFileChanges(t *testing.T) {
	root := t.TempDir()
	writeFile(t, root, "src/pages/index.tsx", "export default function Home() { return <h1>Home</h1>; }\n")
	cfgPath := filepath.Join(root, "krate.config.json")
	write := func(body string, at time.Time) {
		t.Helper()
		if err := os.WriteFile(cfgPath, []byte(body), 0o644); err != nil {
			t.Fatal(err)
		}
		if err := os.Chtimes(cfgPath, at, at); err != nil {
			t.Fatal(err)
		}
	}
	base := time.Now().Add(-time.Hour)
	write(`{"site": {"url": "https://a.example"}}`, base)
	load := func() (*config.Config, error) { return config.Load(root) }
	cfg, err := load()
	if err != nil {
		t.Fatal(err)
	}
	svc := NewService(Options{Root: root, Cfg: cfg, Reload: load})

	get := func() string {
		_, res := invoke(t, svc, "get_config", map[string]any{"prefix": "site.image"})
		return res.Content[0].Text
	}
	if strings.Contains(get(), "og.png") {
		t.Fatal("image set before the edit")
	}
	write(`{"site": {"url": "https://a.example", "image": "https://a.example/og.png"}}`, base.Add(time.Minute))
	if !strings.Contains(get(), "https://a.example/og.png") {
		t.Fatalf("get_config did not pick up the edited config: %s", get())
	}

	write(`{"site": `, base.Add(2*time.Minute))
	if out := get(); !strings.Contains(out, "failed to reload") || !strings.Contains(out, "og.png") {
		t.Fatalf("a broken config should keep the last good one and warn: %s", out)
	}
}
