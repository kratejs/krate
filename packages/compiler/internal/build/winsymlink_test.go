package build

import (
	"go/parser"
	"go/token"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"runtime/debug"
	"strings"
	"testing"

	"github.com/kratejs/krate/packages/compiler/internal/native/gobind"
)

// TestGoDebugFollowsJunctions: the krate binary is built with junctions
// reported as symlinks (go.mod godebug), so esbuild and the resolver follow
// pnpm's node_modules junctions on Windows.
func TestGoDebugFollowsJunctions(t *testing.T) {
	t.Parallel()
	bi, ok := debug.ReadBuildInfo()
	if !ok {
		t.Skip("no build info")
	}
	for _, s := range bi.Settings {
		if s.Key == "DefaultGODEBUG" {
			for _, want := range []string{"winsymlink=0", "winreadlinkvolume=0"} {
				if !strings.Contains(s.Value, want) {
					t.Errorf("DefaultGODEBUG = %q, want %s (godebug in packages/compiler/go.mod)", s.Value, want)
				}
			}
			return
		}
	}
	t.Fatal("DefaultGODEBUG missing from build info; packages/compiler/go.mod must set godebug winsymlink=0")
}

// TestGeneratedMainsSetGoDebug: every main package Krate generates carries
// the junction directives above its package clause, where Go honors them.
func TestGeneratedMainsSetGoDebug(t *testing.T) {
	t.Parallel()
	b := &Builder{Root: t.TempDir()}
	hostPath, err := b.writeGoHostMain(&gobind.Result{Glue: []gobind.Glue{{ImportPath: "example.com/app/.krate/native/glue/x"}}})
	if err != nil {
		t.Fatal(err)
	}
	host, err := os.ReadFile(hostPath)
	if err != nil {
		t.Fatal(err)
	}
	for name, src := range map[string]string{
		"go host":          string(host),
		"release":          releaseMain(nil, false),
		"release+glue":     releaseMain([]string{"example.com/glue"}, true),
		"dev plugin shell": devShellMain,
	} {
		f, err := parser.ParseFile(token.NewFileSet(), name+".go", src, parser.ParseComments|parser.PackageClauseOnly)
		if err != nil {
			t.Fatalf("%s: %v", name, err)
		}
		var got []string
		for _, cg := range f.Comments {
			for _, c := range cg.List {
				if c.Pos() < f.Package && strings.HasPrefix(c.Text, "//go:debug ") {
					got = append(got, c.Text)
				}
			}
		}
		if strings.Join(got, ",") != "//go:debug winsymlink=0,//go:debug winreadlinkvolume=0" {
			t.Errorf("%s: go:debug directives before the package clause = %v", name, got)
		}
	}
}

// TestVendorBundleThroughLinkedNodeModules: a pnpm-shaped node_modules, where
// each package is a link into .pnpm and its dependencies are links next to
// it, bundles for the browser. On Windows the links are NTFS junctions, as
// pnpm makes them.
func TestVendorBundleThroughLinkedNodeModules(t *testing.T) {
	t.Parallel()
	root := t.TempDir()
	cfg := setupIslandProject(t, root, true)
	store := filepath.Join(root, "node_modules", ".pnpm")
	writeProjectFile(t, root, "node_modules/.pnpm/pkg-a@1.0.0/node_modules/pkg-a/package.json", `{"name":"pkg-a","version":"1.0.0","main":"index.js"}`)
	writeProjectFile(t, root, "node_modules/.pnpm/pkg-a@1.0.0/node_modules/pkg-a/index.js", `
		import { b } from 'pkg-b';
		export const a = () => "a" + b();
	`)
	writeProjectFile(t, root, "node_modules/.pnpm/pkg-b@1.0.0/node_modules/pkg-b/package.json", `{"name":"pkg-b","version":"1.0.0","main":"index.js"}`)
	writeProjectFile(t, root, "node_modules/.pnpm/pkg-b@1.0.0/node_modules/pkg-b/index.js", `export const b = () => "linked-dep-ok";`)
	link := func(target, at string) {
		t.Helper()
		if runtime.GOOS == "windows" {
			if out, err := exec.Command("cmd", "/c", "mklink", "/J", at, target).CombinedOutput(); err != nil {
				t.Fatalf("mklink /J: %v (%s)", err, out)
			}
			return
		}
		if err := os.Symlink(target, at); err != nil {
			t.Fatal(err)
		}
	}
	link(filepath.Join(store, "pkg-b@1.0.0", "node_modules", "pkg-b"), filepath.Join(store, "pkg-a@1.0.0", "node_modules", "pkg-b"))
	link(filepath.Join(store, "pkg-a@1.0.0", "node_modules", "pkg-a"), filepath.Join(root, "node_modules", "pkg-a"))
	writeProjectFile(t, root, "src/pages/index.tsx", `
		import { useState } from 'react';
		import { a } from 'pkg-a';
		export default function Home() {
			const [v, setV] = useState('');
			return <button onClick={() => setV(a())}>{v}</button>;
		}
	`)
	out, err := captureBuild(New(root, cfg))
	if err != nil {
		t.Fatalf("build through linked node_modules failed: %v\n%s", err, out)
	}
	found := false
	_ = filepath.WalkDir(filepath.Join(root, "dist"), func(p string, d os.DirEntry, err error) error {
		if err == nil && !d.IsDir() && (strings.HasSuffix(p, ".js") || strings.HasSuffix(p, ".html")) {
			if data, rerr := os.ReadFile(p); rerr == nil && strings.Contains(string(data), "linked-dep-ok") {
				found = true
			}
		}
		return nil
	})
	if !found {
		t.Fatal("the linked dependency's code is not in the output")
	}
}
