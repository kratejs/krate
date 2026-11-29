package build

import (
	"bytes"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

func chunkDiskFiles() map[string]string {
	return map[string]string{
		"src/components/Counter.tsx": counterClientSrc,
		"src/components/Label.tsx": `"use client";
export default function Label({ text }: { text: string }) { return <span class="label">{text}</span>; }
`,
		"src/pages/index.tsx": `import Counter from "../components/Counter";
import Label from "../components/Label";
export default async function Home() {
  const start = await Promise.resolve(2);
  return <main><Counter start={start} label="n"><b>child</b></Counter><Label text="home" /></main>;
}`,
		"src/pages/about.tsx": `import Counter from "../components/Counter";
export default async function About() {
  const start = await Promise.resolve(5);
  return <main><Counter start={start} label="m"><b>about</b></Counter></main>;
}`,
	}
}

// outputFiles reads every file of the build output except the server side
// (.krate), which holds the batch-dependent server bundles.
func outputFiles(t *testing.T, dir string) map[string][]byte {
	t.Helper()
	out := map[string][]byte{}
	err := filepath.WalkDir(dir, func(p string, d os.DirEntry, err error) error {
		if err != nil {
			return err
		}
		if d.IsDir() {
			if d.Name() == ".krate" {
				return filepath.SkipDir
			}
			return nil
		}
		data, err := os.ReadFile(p)
		if err != nil {
			return err
		}
		rel, _ := filepath.Rel(dir, p)
		out[filepath.ToSlash(rel)] = data
		return nil
	})
	if err != nil {
		t.Fatal(err)
	}
	return out
}

// A production build keeps its client chunk checks in .krate/cache: the next
// build of unchanged sources replays them instead of bundling every client
// module again (on a large app those checks are most of the esbuild work the
// pages wait for), and writes the same output. An edit to a client module
// checks that chunk again.
func TestClientChunkChecksAreKeptAcrossBuilds(t *testing.T) {
	t.Parallel()
	b, root := scProject(t, chunkDiskFiles())
	withPreact(t, root)
	b.Prof = NewProfiler(true)
	if err := b.BuildAll(); err != nil {
		t.Fatalf("BuildAll: %v", err)
	}
	if b.chunkDisk == nil || b.chunkDisk.hits.Load() != 0 {
		t.Fatalf("the first build must check every chunk: %+v", b.chunkDisk)
	}
	entries, _ := filepath.Glob(filepath.Join(root, ".krate", "cache", "build", "chunks", "*.json.gz"))
	if len(entries) < 2 {
		t.Fatalf("the checks were not stored: %v", entries)
	}
	first := outputFiles(t, filepath.Join(root, "dist"))

	// A new run, as a second `krate build` is.
	again := New(root, b.Cfg)
	again.Prof = NewProfiler(true)
	if err := again.BuildAll(); err != nil {
		t.Fatalf("second BuildAll: %v", err)
	}
	c := again.chunkDisk
	if c == nil || c.hits.Load() == 0 || c.misses.Load() != 0 {
		t.Fatalf("an unchanged build must replay every check: hits %d, misses %d", c.hits.Load(), c.misses.Load())
	}
	again.Prof.mu.Lock()
	batches := again.Prof.counts["batch:client-chunks"]
	again.Prof.mu.Unlock()
	if batches != 0 {
		t.Errorf("an unchanged build bundled client chunks again (%d batches)", batches)
	}
	second := outputFiles(t, filepath.Join(root, "dist"))
	if len(first) != len(second) {
		t.Errorf("the replayed build wrote %d files, the first %d", len(second), len(first))
	}
	for name, data := range first {
		if !bytes.Equal(second[name], data) {
			t.Errorf("%s differs after the replayed build", name)
		}
	}

	// Editing a client module checks its chunk again.
	writeProjectFile(t, root, "src/components/Label.tsx", strings.Replace(chunkDiskFiles()["src/components/Label.tsx"], `class="label"`, `class="label edited"`, 1))
	past := time.Now().Add(time.Second)
	_ = os.Chtimes(filepath.Join(root, "src", "components", "Label.tsx"), past, past)
	third := New(root, b.Cfg)
	if err := third.BuildAll(); err != nil {
		t.Fatalf("third BuildAll: %v", err)
	}
	if third.chunkDisk.misses.Load() == 0 {
		t.Error("an edited client module replayed its old check")
	}
	if !treeHas(t, filepath.Join(root, "dist", "chunks"), "label edited") {
		t.Error("the edited client module is not in the island chunks")
	}
}

// The chunk text is kept only for chunks a static page scanned (the CSS
// scan); a check stored without it hands a page that needs the text the one
// a separate build gives.
func TestClientChunkCacheKeepsTextOnlyWhenScanned(t *testing.T) {
	t.Parallel()
	b, root := scProject(t, chunkDiskFiles())
	withPreact(t, root)
	if err := b.BuildAll(); err != nil {
		t.Fatalf("BuildAll: %v", err)
	}
	entries, _ := filepath.Glob(filepath.Join(root, ".krate", "cache", "build", "chunks", "*.json.gz"))
	if len(entries) == 0 {
		t.Fatal("no checks stored")
	}
	for _, p := range entries {
		e, ok := readGzipJSON[diskChunk](p)
		if !ok {
			t.Fatalf("%s does not read back", p)
		}
		// These pages render at request time, so no page scanned a text.
		if e.Text != "" || !e.Textless {
			t.Errorf("%s keeps the chunk text of %s though no static page read it", p, e.Key)
		}
		if len(e.Read) == 0 || e.Digest == "" || e.Name == "" {
			t.Errorf("%s misses the files it was checked against: %+v", p, e)
		}
		for _, r := range e.Read {
			if filepath.IsAbs(r) || strings.HasPrefix(r, "dist/") {
				t.Errorf("%s records %s: inputs are relative and never the build's own output", p, r)
			}
		}
	}
}

func treeHas(t *testing.T, dir, text string) bool {
	t.Helper()
	found := false
	_ = filepath.WalkDir(dir, func(p string, d os.DirEntry, err error) error {
		if err != nil || d.IsDir() || found {
			return nil
		}
		if data, err := os.ReadFile(p); err == nil && bytes.Contains(data, []byte(text)) {
			found = true
		}
		return nil
	})
	return found
}

// Precompression keeps the encoded files by their content: a build that
// rewrote an unchanged asset takes its .br and .gz from the cache instead of
// encoding it again, and the entries no build used are removed.
func TestPrecompressCacheReusesEncodings(t *testing.T) {
	t.Parallel()
	out := t.TempDir()
	cacheDir := filepath.Join(t.TempDir(), "precompress")
	js := []byte(strings.Repeat("export const greeting = 'hello world';\n", 200))
	if err := os.WriteFile(filepath.Join(out, "app.js"), js, 0644); err != nil {
		t.Fatal(err)
	}
	if _, err := precompressOutput(out, true, true, newPrecompressCache(cacheDir)); err != nil {
		t.Fatal(err)
	}
	br, _ := os.ReadFile(filepath.Join(out, "app.js.br"))
	want, _ := brotliCompressFor(filepath.Join(out, "app.js"), js)
	if !bytes.Equal(br, want) {
		t.Fatal("the cached run wrote a different encoding than the encoder gives")
	}
	entries, _ := filepath.Glob(filepath.Join(cacheDir, "*", "*"))
	if len(entries) != 2 {
		t.Fatalf("want a brotli and a gzip entry, got %v", entries)
	}
	// Mark the brotli entry: a rewritten file with the same content must take it.
	for _, e := range entries {
		if strings.Contains(filepath.Base(e), ".br") {
			if err := os.WriteFile(e, []byte("from-cache"), 0644); err != nil {
				t.Fatal(err)
			}
		}
	}
	later := time.Now().Add(2 * time.Second)
	_ = os.Chtimes(filepath.Join(out, "app.js"), later, later)
	c := newPrecompressCache(cacheDir)
	if _, err := precompressOutput(out, true, true, c); err != nil {
		t.Fatal(err)
	}
	if br, _ := os.ReadFile(filepath.Join(out, "app.js.br")); string(br) != "from-cache" {
		t.Fatalf("a rewritten unchanged file was encoded again: %q", br[:min(len(br), 20)])
	}
	// A file that changed gets a new entry; the old one goes at prune.
	if err := os.WriteFile(filepath.Join(out, "app.js"), append(js, []byte("export const x = 1;\n")...), 0644); err != nil {
		t.Fatal(err)
	}
	_ = os.Chtimes(filepath.Join(out, "app.js"), later.Add(time.Second), later.Add(time.Second))
	c = newPrecompressCache(cacheDir)
	if _, err := precompressOutput(out, true, true, c); err != nil {
		t.Fatal(err)
	}
	c.prune()
	left, _ := filepath.Glob(filepath.Join(cacheDir, "*", "*"))
	if len(left) != 2 {
		t.Fatalf("prune must keep only this build's two entries, got %v", left)
	}
}
