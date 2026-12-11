package build

import (
	"path/filepath"
	"strings"
	"testing"

	"github.com/evanw/esbuild/pkg/api"
)

// TestInnerResolvePluginsCompose: the plugins that resolve an import again
// from their own callback run in one build (a real-React island reaching a
// project module that imports a Node built-in, a stylesheet and an asset).
// Each inner resolve reaches the others, which resolve again; with one private
// marker per plugin they overwrote each other's and recursed until the stack
// overflowed. Every order of the plugins must finish.
func TestInnerResolvePluginsCompose(t *testing.T) {
	t.Parallel()
	root := t.TempDir()
	writeProjectFile(t, root, "src/entry.ts", "import { id, logo } from './lib';\nconsole.log(id('x'), logo);\n")
	writeProjectFile(t, root, "src/lib.ts", "import crypto from 'crypto';\nimport './widget.css';\nimport logo from './logo.png';\nexport { logo };\nexport function id(s: string) { return crypto.createHash(s); }\n")
	writeProjectFile(t, root, "src/widget.css", ".widget{color:red}\n")
	writeProjectFile(t, root, "src/logo.png", "png")

	orders := [][]int{{0, 1, 2}, {1, 0, 2}, {2, 1, 0}, {1, 2, 0}}
	for _, order := range orders {
		guard := &unavailableGuard{root: root, msgs: map[string]api.Message{}}
		sink := &islandCSSSink{root: root, seen: map[string]bool{}, assets: map[string]string{}}
		all := []api.Plugin{purePrunePluginMemo(root, &resolveMemo{}), guard.plugin(), islandCSSPlugin(sink)}
		var plugins []api.Plugin
		for _, i := range order {
			plugins = append(plugins, all[i])
		}
		res := api.Build(api.BuildOptions{
			AbsWorkingDir: root,
			EntryPoints:   []string{filepath.Join(root, "src", "entry.ts")},
			Bundle:        true,
			Write:         false,
			Format:        api.FormatESModule,
			Outdir:        filepath.Join(root, "out"),
			LogLevel:      api.LogLevelSilent,
			Plugins:       plugins,
		})
		if len(res.Errors) > 0 || len(res.OutputFiles) != 1 {
			t.Fatalf("order %v: build: %v", order, res.Errors)
		}
		out := string(res.OutputFiles[0].Contents)
		if !strings.Contains(out, unavailableMarker) {
			t.Errorf("order %v: the crypto import was not stubbed:\n%s", order, out)
		}
		if errs := guard.errors(res.OutputFiles); len(errs) != 1 || !strings.Contains(errs[0].Text, `"crypto"`) {
			t.Errorf("order %v: want one error for the crypto import, got %v", order, errs)
		}
		if len(sink.files) != 1 {
			t.Errorf("order %v: want the stylesheet recorded once, got %v", order, sink.files)
		}
	}
}

func TestInnerResolveMarkKeepsChain(t *testing.T) {
	t.Parallel()
	m := innerResolveBy(nil, "a")
	m = innerResolveBy(m, "b")
	if !resolvedBy(m, "a") || !resolvedBy(m, "b") || resolvedBy(m, "c") || resolvedBy("a", "a") {
		t.Fatalf("mark %q", m.by)
	}
	if innerResolveBy(m, "a") != m {
		t.Fatal("marking again grew the chain")
	}
	if resolvedBy(innerResolveBy(nil, "ab"), "b") {
		t.Fatal("a plugin name matched inside another")
	}
}
