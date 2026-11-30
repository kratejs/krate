package build

import (
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/kratejs/krate/packages/compiler/internal/config"
)

// buildImageSite builds files with two public images and src/photo.png.
func buildImageSite(t *testing.T, files map[string]string) (string, error) {
	t.Helper()
	root := t.TempDir()
	writePNG(t, filepath.Join(root, "public", "small.png"), solidImage(200, 100))
	writePNG(t, filepath.Join(root, "public", "square.png"), solidImage(300, 300))
	writePNG(t, filepath.Join(root, "src", "photo.png"), solidImage(120, 60))
	for rel, src := range files {
		writeFileRel(t, root, rel, src)
	}
	cfg := config.Default()
	cfg.PagesDir = filepath.Join(root, "src", "pages")
	cfg.OutDir = filepath.Join(root, "dist")
	cfg.PublicDir = filepath.Join(root, "public")
	err := New(root, cfg).BuildAll()
	return cfg.OutDir, err
}

var imageWrapperFiles = map[string]string{
	"src/components/frame.tsx": `export default function Frame(props: any) { return <Image {...props} />; }
export const Thumb = ({ src, ...rest }: any) => <Image src={src} {...rest} />;`,
	"src/components/tile.tsx": `import { Thumb } from './frame';
export default function Tile({ src, label }: { src: string; label: string }) {
  return <figure><Thumb src={src} alt={label} width={40} height={40} /></figure>;
}`,
}

// TestImageWrapperResolvesSrcPerCallSite: a component that passes src
// through its props to <Image> lowers it for each call site that passes a
// build-time value: a literal, an imported image and a list item.
func TestImageWrapperResolvesSrcPerCallSite(t *testing.T) {
	t.Parallel()
	files := map[string]string{
		"src/pages/index.tsx": `import Frame, { Thumb } from '../components/frame';
import Tile from '../components/tile';
import photo from '../photo.png';
const rows = [{ src: '/small.png', label: 'a' }, { src: '/square.png', label: 'b' }];
export default function P() {
  return <main>
    <Frame src="/small.png" alt="lit" width={100} height={50} />
    <Thumb src={photo} alt="imported" width={60} height={30} />
    {rows.map((r) => <Tile key={r.label} src={r.src} label={r.label} />)}
  </main>;
}`,
	}
	for k, v := range imageWrapperFiles {
		files[k] = v
	}
	out, err := buildImageSite(t, files)
	if err != nil {
		t.Fatal(err)
	}
	data, rerr := os.ReadFile(filepath.Join(out, "index.html"))
	if rerr != nil {
		t.Fatal(rerr)
	}
	html := string(data)
	if n := strings.Count(html, "<picture>"); n != 4 {
		t.Errorf("want 4 lowered images, got %d:\n%s", n, html)
	}
	for _, want := range []string{`src=/small.png alt=lit`, `alt=imported`, `src=/small.png alt=a`, `src=/square.png alt=b`} {
		if !strings.Contains(html, want) {
			t.Errorf("missing %q in:\n%s", want, html)
		}
	}
	if !strings.Contains(html, `src=/assets/photo-`) {
		t.Errorf("the imported image should keep its asset URL:\n%s", html)
	}
}

// TestImageWrapperStateSrcIsKR8803: a src only known at run time still fails,
// and the hint covers the wrapper case.
func TestImageWrapperStateSrcIsKR8803(t *testing.T) {
	t.Parallel()
	files := map[string]string{
		"src/pages/index.tsx": `'use client';
import { useState } from 'react';
import Frame from '../components/frame';
export default function P() {
  const [src, setSrc] = useState('/small.png');
  return <main><button onClick={() => setSrc('/square.png')}>x</button><Frame src={src} alt="s" width={10} height={10} /></main>;
}`,
	}
	for k, v := range imageWrapperFiles {
		files[k] = v
	}
	_, err := buildImageSite(t, files)
	if err == nil || !strings.Contains(err.Error(), "KR8803") || !strings.Contains(err.Error(), "wrapper component") {
		t.Fatalf("want KR8803 with the wrapper hint, got %v", err)
	}
}
