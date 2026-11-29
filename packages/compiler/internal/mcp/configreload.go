package mcp

import (
	"fmt"
	"os"
	"path/filepath"
	"strings"

	"github.com/kratejs/krate/packages/compiler/internal/config"
)

// configInputs are the project files whose edits change the resolved config.
var configInputs = []string{
	"krate.config.ts", "krate.config.js", "krate.config.mjs", "krate.config.mts", "krate.config.json",
	"tsconfig.json",
}

// configStamp fingerprints the config inputs (and relative extends files) by
// size and modification time.
func configStamp(root string, cfg *config.Config) string {
	names := append([]string(nil), configInputs...)
	if cfg != nil {
		for _, ext := range cfg.Extends {
			if strings.HasPrefix(ext, ".") {
				names = append(names, ext)
			}
		}
	}
	var b strings.Builder
	for _, name := range names {
		info, err := os.Stat(filepath.Join(root, name))
		if err != nil {
			continue
		}
		fmt.Fprintf(&b, "%s:%d:%d;", name, info.Size(), info.ModTime().UnixNano())
	}
	return b.String()
}

// refreshConfig reloads the project config when one of its input files
// changed since it was last loaded, so a tool call after an edit to
// krate.config.ts builds with the edited config. A config that fails to load
// keeps the last good one and is reported by configWarning.
func (s *Service) refreshConfig() {
	if s.reload == nil {
		return
	}
	s.cfgMu.RLock()
	stamp := configStamp(s.root, s.cfg)
	same := stamp == s.cfgStamp
	s.cfgMu.RUnlock()
	if same {
		return
	}
	s.cfgMu.Lock()
	defer s.cfgMu.Unlock()
	if stamp = configStamp(s.root, s.cfg); stamp == s.cfgStamp {
		return
	}
	s.cfgStamp = stamp
	cfg, err := s.reload()
	if err != nil {
		s.cfgErr = err
		return
	}
	s.cfgErr = nil
	s.cfg = cfg
	s.builder = newBuilder(Options{Root: s.root, Cfg: cfg, Env: s.env, Verbose: s.verbose})
	s.logMessage("info", "reloaded project config")
}

// configWarning is the note prepended to tool output while the config on
// disk does not load.
func (s *Service) configWarning() string {
	if s.cfgErr == nil {
		return ""
	}
	return "Warning: the project config failed to reload, so this result uses the last config that loaded: " + s.cfgErr.Error() + "\n\n"
}
