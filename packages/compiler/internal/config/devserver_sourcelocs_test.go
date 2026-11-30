package config

import "testing"

func TestDevServerSourceLocations(t *testing.T) {
	t.Parallel()
	cfg := Default()
	if cfg.DevServer.SourceLocations {
		t.Fatal("source locations are on by default")
	}
	if err := applyConfigProp(cfg, "devServer", map[string]interface{}{"sourceLocations": true}); err != nil {
		t.Fatal(err)
	}
	if !cfg.DevServer.SourceLocations {
		t.Error("devServer.sourceLocations was not applied")
	}
	if err := applyConfigProp(cfg, "devServer", map[string]interface{}{"sourceLocations": "yes"}); err == nil {
		t.Error("a non-boolean value was accepted")
	}
	if !knownNestedKeys["devServer"]["sourceLocations"] {
		t.Error("devServer.sourceLocations is not a known key")
	}
}
