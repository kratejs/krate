package build

import (
	"encoding/json"

	"github.com/kratejs/krate/packages/compiler/internal/renderer"
)

// staticRuntime reports whether every page script of this build runs next to
// a runtime that exports the entry points page scripts otherwise probe for
// (renderer.EmitResult.StaticRuntime). That holds for a production build whose
// runtime package describes its pieces: the runtime chunk then always holds
// the core and the configured router. Dev builds and older runtime packages
// keep the probes.
func (b *Builder) staticRuntime() bool {
	if b.DevMode {
		return false
	}
	return runtimeExportsEntryPoints(loadNamedBundleFromDisk(b.Root, "krate-features.json"), b.Cfg.SPAEnabled())
}

// runtimeExportsEntryPoints reports whether the runtime feature manifest raw
// lists every probed entry point in the pieces a runtime chunk always has.
func runtimeExportsEntryPoints(raw string, spa bool) bool {
	var m runtimeFeatureManifest
	if raw == "" || json.Unmarshal([]byte(raw), &m) != nil || m.Version != 1 || m.Core.File == "" {
		return false
	}
	router := "router"
	if !spa {
		router = "router-lite"
	}
	return exportsAll(m.Core.Exports, renderer.PageScriptCoreExports) &&
		exportsAll(m.Feature[router].Exports, renderer.PageScriptRouterExports)
}

func exportsAll(exports, names []string) bool {
	set := make(map[string]bool, len(exports))
	for _, name := range exports {
		set[name] = true
	}
	for _, name := range names {
		if !set[name] {
			return false
		}
	}
	return true
}
