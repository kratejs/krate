package build

import (
	"fmt"
	"os"
	"path/filepath"
	"reflect"
	"regexp"
	"strings"
	"testing"

	"github.com/kratejs/krate/packages/compiler/internal/config"
	"github.com/kratejs/krate/packages/compiler/internal/css"
)

func pages(idx ...int) pageSet {
	var s pageSet
	for _, i := range idx {
		s.add(i)
	}
	return s
}

func TestPlanCSSSheets(t *testing.T) {
	t.Parallel()
	all := pages(0, 1, 2, 3, 4, 5, 6, 7, 8, 9)
	cases := []struct {
		name  string
		gz    []int
		users []pageSet
		want  []int
	}{
		{
			// A theme on every page and the page's own CSS stay apart.
			name: "shared then own", gz: []int{8000, 3000}, users: []pageSet{all, pages(0)}, want: []int{1, 2},
		},
		{
			// Sources always used together are one file.
			name: "same pages", gz: []int{300, 400, 500, 8000}, users: []pageSet{pages(0, 1), pages(0, 1), pages(0, 1), all}, want: []int{3, 4},
		},
		{
			// A small source used on fewer pages is not folded into the
			// theme every page shares: it stays a file of its own.
			name: "small stays out of the shared theme", gz: []int{600, 8000}, users: []pageSet{pages(0, 1, 2, 3), all}, want: []int{1, 2},
		},
		{
			// A small source used on nearly the same pages as its neighbour
			// joins it.
			name: "small joins alike neighbour", gz: []int{1000, 600, 8000}, users: []pageSet{pages(0, 1, 2, 3), pages(0, 1, 2, 3, 4), all}, want: []int{2, 3},
		},
		{
			// Never more than maxPageSheets files.
			name: "cap", gz: []int{5000, 5000, 5000, 5000, 5000, 5000, 5000},
			users: []pageSet{pages(0), pages(1, 0), pages(2, 0), pages(3, 0), pages(4, 0), pages(5, 0), pages(6, 0)},
			want:  nil,
		},
	}
	for _, c := range cases {
		got := planCSSSheets(c.gz, c.users)
		if c.want == nil {
			if len(got) != maxPageSheets || got[len(got)-1] != len(c.gz) {
				t.Errorf("%s: got %v, want %d groups ending at %d", c.name, got, maxPageSheets, len(c.gz))
			}
			continue
		}
		if !reflect.DeepEqual(got, c.want) {
			t.Errorf("%s: got %v, want %v", c.name, got, c.want)
		}
	}
}

// bigCSS returns n distinct rules, enough to be over cssRequestCost gzipped.
func bigCSS(prefix string, n int) string {
	var sb strings.Builder
	x := uint32(2463534242)
	next := func() uint32 { x ^= x << 13; x ^= x >> 17; x ^= x << 5; return x }
	for i := 0; i < n; i++ {
		fmt.Fprintf(&sb, ".%s-%d{color:#%06x;margin:%dpx %dpx}\n", prefix, i, next()%0xffffff, next()%97, next()%89)
	}
	return sb.String()
}

var sheetLinkRe = regexp.MustCompile(`href="?/(styles\.[a-z0-9]+\.css)`)

func linkedSheets(t *testing.T, path string) []string {
	t.Helper()
	data, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	var out []string
	for _, m := range sheetLinkRe.FindAllStringSubmatch(string(data), -1) {
		out = append(out, m[1])
	}
	return out
}

// TestPageCSSSplitBySource: two pages importing the same stylesheet link one
// shared file for it, followed by a file with their own CSS, in import order.
func TestPageCSSSplitBySource(t *testing.T) {
	t.Parallel()
	root := t.TempDir()
	writeProjectFile(t, root, "src/lib/shared.css", bigCSS("shared", 400))
	writeProjectFile(t, root, "src/pages/a.css", ".own-a{color:red}")
	writeProjectFile(t, root, "src/pages/b.css", ".own-b{color:blue}")
	writePage(t, root, "a.tsx", "import '../lib/shared.css';\nimport './a.css';\nexport default function A() { return <h1 class=\"own-a shared-1\">A</h1>; }")
	writePage(t, root, "b.tsx", "import '../lib/shared.css';\nimport './b.css';\nexport default function B() { return <h1 class=\"own-b shared-2\">B</h1>; }")
	cfg := config.Default()
	cfg.Resolve(root)
	cfg.Tailwind.Enabled = false
	if err := New(root, cfg).BuildAll(); err != nil {
		t.Fatal(err)
	}
	a := linkedSheets(t, filepath.Join(cfg.OutDir, "a", "index.html"))
	b := linkedSheets(t, filepath.Join(cfg.OutDir, "b", "index.html"))
	if len(a) != 2 || len(b) != 2 {
		t.Fatalf("want 2 stylesheets per page, got a=%v b=%v", a, b)
	}
	if a[0] != b[0] {
		t.Fatalf("the shared stylesheet should be one file: a=%v b=%v", a, b)
	}
	read := func(f string) string {
		data, err := os.ReadFile(filepath.Join(cfg.OutDir, f))
		if err != nil {
			t.Fatal(err)
		}
		return string(data)
	}
	if s := read(a[0]); !strings.Contains(s, ".shared-399") || strings.Contains(s, "own-a") || strings.Contains(s, "krate:css-part") {
		t.Fatalf("shared sheet has the wrong content: %.200q", s)
	}
	if s := read(a[1]); !strings.Contains(s, ".own-a") || strings.Contains(s, "shared-") {
		t.Fatalf("page sheet has the wrong content: %.200q", s)
	}
}

// TestPageCSSDevModeOneSheet: a dev build keeps one stylesheet per page, in
// the same source order.
func TestPageCSSDevModeOneSheet(t *testing.T) {
	t.Parallel()
	root := t.TempDir()
	cfg := config.Default()
	cfg.Resolve(root)
	cfg.Minify = false
	b := New(root, cfg)
	b.DevMode = true
	if err := os.MkdirAll(cfg.OutDir, 0o755); err != nil {
		t.Fatal(err)
	}
	raw := css.PartMarker("/shared.css") + bigCSS("shared", 200) + css.PartMarker("") + ".own{color:red}"
	r := &PageResult{Page: "a.tsx", OutName: "a", CSS: raw}
	if _, err := b.writePageCSS([]*PageResult{r}); err != nil {
		t.Fatal(err)
	}
	if len(r.CSSFiles) != 1 {
		t.Fatalf("dev build: want one sheet, got %v", r.CSSFiles)
	}
	data, err := os.ReadFile(filepath.Join(cfg.OutDir, r.CSSFiles[0]))
	if err != nil {
		t.Fatal(err)
	}
	s := string(data)
	if strings.Contains(s, "krate:css-part") || strings.Index(s, ".shared-0") > strings.Index(s, ".own") {
		t.Fatalf("dev sheet lost the source order or kept a marker: %.200q", s)
	}
}

// TestPageCSSApplyAcrossSources: `@apply` in one source of a page expands a
// `@utility` that another source (here a package stylesheet) defines, now that
// each source is processed on its own.
func TestPageCSSApplyAcrossSources(t *testing.T) {
	t.Parallel()
	root := t.TempDir()
	writeProjectFile(t, root, "node_modules/twlib/package.json", `{"name":"twlib","version":"1.0.0"}`)
	writeProjectFile(t, root, "node_modules/twlib/lib.css", "@utility brandy { color: #123456; letter-spacing: 3px; }\n"+bigCSS("lib", 300))
	writeProjectFile(t, root, "src/pages/a.module.css", ".box { @apply brandy; padding: 1px; }")
	writePage(t, root, "a.tsx", "import 'twlib/lib.css';\nimport s from './a.module.css';\nexport default function A() { return <h1 class={s.box}>A</h1>; }")
	cfg := config.Default()
	cfg.Resolve(root)
	cfg.Tailwind.Enabled = true
	if err := New(root, cfg).BuildAll(); err != nil {
		t.Fatal(err)
	}
	var own string
	for _, f := range linkedSheets(t, filepath.Join(cfg.OutDir, "a", "index.html")) {
		data, err := os.ReadFile(filepath.Join(cfg.OutDir, f))
		if err != nil {
			t.Fatal(err)
		}
		if strings.Contains(string(data), "padding:1px") {
			own = string(data)
		}
	}
	if own == "" {
		t.Fatal("no stylesheet carries the page's module CSS")
	}
	if strings.Contains(own, "@apply") || !strings.Contains(own, "letter-spacing:3px") {
		t.Fatalf("@apply brandy was not expanded from the package's @utility: %q", own)
	}
}

func TestPageCSSDevMemoInvalidation(t *testing.T) {
	root := t.TempDir()
	cfg := config.Default()
	cfg.Resolve(root)
	b := New(root, cfg)
	b.DevMode = true
	if err := os.MkdirAll(cfg.OutDir, 0755); err != nil {
		t.Fatal(err)
	}
	raw := `@import "./theme.css";
@font-face{font-family: Test;src:url("/test.woff2") format("woff2")}
` + bigCSS("shared", 4000)
	render := func(builder *Builder) (string, []fontFace) {
		t.Helper()
		page := &PageResult{Page: "a.tsx", OutName: "a", CSS: raw}
		if _, err := builder.writePageCSS([]*PageResult{page}); err != nil {
			t.Fatal(err)
		}
		return readOut(t, root, filepath.Join(filepath.Base(cfg.OutDir), page.CSSFiles[0])), page.FontURLs
	}
	writeFileRel(t, root, "theme.css", ".theme { color: red }")
	first, fonts := render(b)
	if !b.devSheet.scanned || len(fonts) != 1 || !strings.Contains(first, "red") {
		t.Fatalf("missing memo, font or import: %v %.100q", fonts, first)
	}
	if again, f := render(b); first != again || !reflect.DeepEqual(fonts, f) {
		t.Fatal("unchanged output changed")
	}
	writeFileRel(t, root, "theme.css", ".theme { color: blue }")
	for _, minify := range []bool{true, false} {
		cfg.Minify, cfg.MinifyCSS = minify, minify
		cfg.Fonts.PreloadLimit = -1
		got, f := render(b)
		clean := New(root, cfg)
		clean.DevMode = true
		want, wf := render(clean)
		if got != want || !strings.Contains(got, "blue") || !reflect.DeepEqual(f, wf) {
			t.Fatalf("stale stylesheet or preload list: %v %.100q", f, got)
		}
	}
}
