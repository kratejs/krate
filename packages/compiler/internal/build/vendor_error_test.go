package build

import (
	"strings"
	"testing"

	"github.com/evanw/esbuild/pkg/api"
)

func TestVendorErrorSubject(t *testing.T) {
	t.Parallel()
	used := []vendorImport{
		{Source: "@codemirror/state", File: "src/pages/a.tsx"},
		{Source: "@codemirror/language", File: "src/pages/b.tsx"},
	}
	for _, tc := range []struct {
		name     string
		msg      api.Message
		wantFile string
		wantPkg  string
		wantMsg  string
	}{
		{
			name:     "transitive dependency missing in a page package",
			msg:      api.Message{Text: `Could not resolve "@lezer/common"`, Location: &api.Location{File: "node_modules/@codemirror/language/dist/index.js"}},
			wantFile: "src/pages/b.tsx", wantPkg: "@codemirror/language",
			wantMsg: `Could not resolve "@lezer/common" (imported by node_modules/@codemirror/language/dist/index.js)`,
		},
		{
			name:     "pnpm store path",
			msg:      api.Message{Text: `Could not resolve "@lezer/common"`, Location: &api.Location{File: `node_modules\.pnpm\@codemirror+language@6.0.0\node_modules\@codemirror\language\dist\index.js`}},
			wantFile: "src/pages/b.tsx", wantPkg: "@codemirror/language",
			wantMsg: `Could not resolve "@lezer/common" (imported by node_modules/@codemirror/language/dist/index.js)`,
		},
		{
			name:     "package the page does not import",
			msg:      api.Message{Text: `Could not resolve "x"`, Location: &api.Location{File: "node_modules/@lezer/highlight/dist/index.js"}},
			wantFile: "src/pages/a.tsx", wantPkg: "@lezer/highlight",
			wantMsg: `Could not resolve "x" (imported by node_modules/@lezer/highlight/dist/index.js)`,
		},
		{
			name:     "the page's own import fails",
			msg:      api.Message{Text: `Could not resolve "@codemirror/language"`, Location: &api.Location{File: "krate-vendor.js"}},
			wantFile: "src/pages/b.tsx", wantPkg: "@codemirror/language",
			wantMsg: `Could not resolve "@codemirror/language"`,
		},
		{
			name:     "no location",
			msg:      api.Message{Text: "something broke"},
			wantFile: "src/pages/a.tsx", wantPkg: "@codemirror/state", wantMsg: "something broke",
		},
	} {
		u, pkg, msg := vendorErrorSubject(used, tc.msg)
		if u.File != tc.wantFile || pkg != tc.wantPkg || msg != tc.wantMsg {
			t.Errorf("%s: got (%s, %s, %q), want (%s, %s, %q)", tc.name, u.File, pkg, msg, tc.wantFile, tc.wantPkg, tc.wantMsg)
		}
	}
}

// TestVendorErrorNamesFailingPackage: when a dependency of a page package is
// missing, the error names the package and file holding the failing import,
// not the page's first import.
func TestVendorErrorNamesFailingPackage(t *testing.T) {
	t.Parallel()
	root := t.TempDir()
	cfg := setupIslandProject(t, root, true)
	writeProjectFile(t, root, "node_modules/pkg-ok/package.json", `{"name":"pkg-ok","version":"1.0.0","main":"index.js"}`)
	writeProjectFile(t, root, "node_modules/pkg-ok/index.js", `export const ok = () => "ok";`)
	writeProjectFile(t, root, "node_modules/pkg-broken/package.json", `{"name":"pkg-broken","version":"1.0.0","main":"index.js"}`)
	writeProjectFile(t, root, "node_modules/pkg-broken/index.js", `
		import { dep } from 'missing-dep';
		export const broken = () => dep;
	`)
	writeProjectFile(t, root, "src/pages/index.tsx", `
		import { useState } from 'react';
		import { ok } from 'pkg-ok';
		import { broken } from 'pkg-broken';
		export default function Home() {
			const [v, setV] = useState('');
			return <button onClick={() => setV(ok() + broken())}>{v}</button>;
		}
	`)
	out, err := captureBuild(New(root, cfg))
	if err == nil {
		t.Fatalf("want a build error:\n%s", out)
	}
	all := out + err.Error()
	if !strings.Contains(all, `cannot bundle "pkg-broken" for the browser: Could not resolve "missing-dep" (imported by node_modules/pkg-broken/index.js)`) {
		t.Fatalf("the error must name the failing package and file:\n%s", all)
	}
	if strings.Contains(all, `cannot bundle "pkg-ok"`) {
		t.Fatalf("the error blames the wrong package:\n%s", all)
	}
}
