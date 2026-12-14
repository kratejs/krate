package bundler

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestModuleCachePublicationUsesParsedInput(t *testing.T) {
	root := t.TempDir()
	path := filepath.Join(root, "file")
	old := "before" + strings.Repeat("x", 600000)
	if err := os.WriteFile(path, []byte(old), 0644); err != nil {
		t.Fatal(err)
	}
	info, err := os.Stat(path)
	if err != nil {
		t.Fatal(err)
	}
	b := New(root)
	if _, err = b.readInput(path); err != nil {
		t.Fatal(err)
	}
	write := func(data string) {
		t.Helper()
		if err := os.WriteFile(path, []byte(data), 0644); err != nil {
			t.Fatal(err)
		}
		if err := os.Chtimes(path, info.ModTime(), info.ModTime()); err != nil {
			t.Fatal(err)
		}
		b.cache.ResetResolver()
	}
	write("change" + old[6:])
	stamp, size, hash := info.ModTime(), info.Size(), b.inputs[path]
	b.cache.putProgram(path, &programEntry{mtime: stamp, size: size, hash: hash})
	b.cache.putAsset(path, &assetEntry{mtime: stamp, size: size, hash: hash})
	b.cache.putCSS(path, &cssEntry{mtime: stamp, size: size, hash: hash})
	deps := b.snapshotCSSDeps(map[string]bool{path: true})
	check := func(want bool) {
		t.Helper()
		_, prog := b.cache.getProgram(path, stamp, size)
		_, asset := b.cache.getAsset(path, stamp, size)
		_, css := b.cache.getCSS(path, stamp, size)
		dep := b.cache.cssDepsCurrent(deps)
		if prog != want || asset != want || css != want || dep != want {
			t.Fatalf("want %v, got program=%v asset=%v css=%v dep=%v", want, prog, asset, css, dep)
		}
	}
	check(false)
	write(old)
	check(true)
}

func TestModuleCacheNestedComposition(t *testing.T) {
	root := t.TempDir()
	write := func(file, content string) string {
		t.Helper()
		path := filepath.Join(root, file)
		if err := os.WriteFile(path, []byte(content), 0644); err != nil {
			t.Fatal(err)
		}
		return path
	}
	page := write("page.tsx", `import s from "./top.module.css"; export default function Page(){return <main class={s.top}/> }`)
	top := write("top.module.css", `.top{composes: mid from "./mid.module.css";}`)
	write("mid.module.css", `.mid{composes: leaf from "./leaf.module.css";}`)
	write("leaf.module.css", `.leaf{composes: before from global;}`)
	cache := NewModuleCache()
	render := func(c *ModuleCache) string {
		t.Helper()
		c.ResetResolver()
		b := New(root)
		b.SetModuleCache(c)
		bundle, err := b.Bundle(page)
		if err != nil {
			t.Fatal(err)
		}
		return bundle.CSSModules[top].Mappings["top"]
	}
	old := render(cache)
	write("leaf.module.css", `.leaf{composes: after from global;}`)
	got := render(cache)
	want := render(NewModuleCache())
	if old == want || got != want {
		t.Fatalf("before=%q after=%q clean=%q", old, got, want)
	}
}
