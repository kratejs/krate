package migrate

import (
	"encoding/json"
	"os"
	"path/filepath"
	"regexp"
	"strings"
	"testing"
)

const lenisProvider = `"use client";

import { ReactLenis, useLenis, type LenisRef } from "lenis/react";
import "lenis/dist/lenis.css";

export function Providers({ children }: { children: any }) {
  useLenis(({ scroll }) => scroll);
  return <ReactLenis root options={{ lerp: 0.1 }}>{children}</ReactLenis>;
}
`

const lenisAlias = `"use client";
import Scroller, { Lenis as Wrap, useLenis as useL } from 'lenis/react';
import Lenis from 'lenis';
import Snap from 'lenis/snap';
import type { LenisOptions } from 'lenis';

export const o: LenisOptions = {};
export function A() {
  const l = useL();
  const s = new Snap(new Lenis(), { type: 'mandatory' });
  return <Scroller><Wrap root>{String(!!l && !!s)}</Wrap></Scroller>;
}
`

const lenisLegacy = `"use client";
import { ReactLenis } from '@studio-freight/react-lenis';
import Lenis from '@studio-freight/lenis';
import { useLenis as useVue } from 'lenis/vue';
export const C = () => <ReactLenis root>{String(Lenis && useVue)}</ReactLenis>;
`

func lenisProject(t *testing.T, extra map[string]string) string {
	t.Helper()
	files := map[string]string{
		"package.json":          `{"dependencies":{"next":"16.0.0","react":"19.3.1","react-dom":"19.3.1","lenis":"1.3.29","@krate/runtime":"0.5.0"}}`,
		"src/app/providers.tsx": lenisProvider,
		"src/app/layout.tsx":    "import { Providers } from './providers';\nexport default function L({ children }: { children: any }) { return <html><body><Providers>{children}</Providers></body></html>; }\n",
		"src/app/page.tsx":      "export default function P() { return <main>hi</main>; }\n",
	}
	for k, v := range extra {
		files[k] = v
	}
	root := t.TempDir()
	for rel, body := range files {
		writeNextFile(t, root, rel, body)
	}
	return root
}

func TestMigrateLenisToKrateScroll(t *testing.T) {
	rep, err := ScanNextWithOptions(lenisProject(t, map[string]string{
		"src/components/alias.tsx": lenisAlias,
		"src/app/page.tsx":         "import { A } from '../components/alias';\nexport default function P() { return <main><A /></main>; }\n",
	}), ScanOptions{})
	if err != nil {
		t.Fatal(err)
	}
	prov := plannedBody(t, rep, "src/app/providers.tsx")
	for _, want := range []string{
		`import { ReactLenis, useLenis, type LenisRef } from "@krate/scroll";`,
		`import "@krate/scroll/style.css";`,
	} {
		if !strings.Contains(prov, want) {
			t.Errorf("providers missing %q:\n%s", want, prov)
		}
	}
	alias := plannedBody(t, rep, "src/components/alias.tsx")
	for _, want := range []string{
		`import { ReactLenis as Scroller, ReactLenis as Wrap, useLenis as useL } from '@krate/scroll';`,
		`import Lenis from '@krate/scroll';`,
		`import Snap from '@krate/scroll/snap';`,
		`import type { LenisOptions } from '@krate/scroll';`,
	} {
		if !strings.Contains(alias, want) {
			t.Errorf("alias missing %q:\n%s", want, alias)
		}
	}
	var pkg struct {
		Dependencies map[string]string `json:"dependencies"`
	}
	if err := json.Unmarshal([]byte(plannedBody(t, rep, "package.json")), &pkg); err != nil {
		t.Fatal(err)
	}
	if pkg.Dependencies["@krate/scroll"] == "" {
		t.Errorf("@krate/scroll was not added: %v", pkg.Dependencies)
	}
	if !warned(rep, "moved 2 modules from lenis to @krate/scroll") {
		t.Errorf("missing summary warning: %v", rep.Warnings)
	}
	for _, m := range rep.Manual {
		if strings.Contains(m.Reason, "lenis") {
			t.Errorf("unexpected manual item %+v", m)
		}
	}
}

func TestMigrateLenisLegacyPackagesAndVue(t *testing.T) {
	rep, err := ScanNextWithOptions(lenisProject(t, map[string]string{
		"src/components/legacy.tsx": lenisLegacy,
		"src/app/page.tsx":          "import { C } from '../components/legacy';\nexport default function P() { return <main><C /></main>; }\n",
	}), ScanOptions{})
	if err != nil {
		t.Fatal(err)
	}
	legacy := plannedBody(t, rep, "src/components/legacy.tsx")
	for _, want := range []string{
		`import { ReactLenis } from '@krate/scroll';`,
		`import Lenis from '@krate/scroll';`,
		`from 'lenis/vue';`,
	} {
		if !strings.Contains(legacy, want) {
			t.Errorf("legacy missing %q:\n%s", want, legacy)
		}
	}
	found := false
	for _, m := range rep.Manual {
		if strings.Contains(m.Reason, "lenis/vue") && m.Source == "src/components/legacy.tsx" {
			found = true
		}
	}
	if !found {
		t.Errorf("lenis/vue is not reported: %+v", rep.Manual)
	}
}

func TestRewriteLenisReactClause(t *testing.T) {
	for in, want := range map[string]string{
		"ReactLenis":                         "{ ReactLenis as ReactLenis }",
		"{ Lenis }":                          "{ ReactLenis as Lenis }",
		"{ Lenis as L, useLenis }":           "{ ReactLenis as L, useLenis }",
		"type { LenisRef, LenisProps as P }": "type { LenisRef, LenisProps as P }",
		"{ default as D, type LenisRef }":    "{ ReactLenis as D, type LenisRef }",
		"* as ns":                            "* as ns",
	} {
		if got, _ := rewriteLenisReactClause(in); got != want {
			t.Errorf("rewriteLenisReactClause(%q) = %q, want %q", in, got, want)
		}
	}
}

func TestKrateScrollNamesExist(t *testing.T) {
	pkg := filepath.Join("..", "..", "..", "scroll", "src")
	var src strings.Builder
	for _, f := range []string{"index.ts", "shared.ts", filepath.Join("island", "index.ts")} {
		data, err := os.ReadFile(filepath.Join(pkg, f))
		if err != nil {
			t.Skipf("packages/scroll not found: %v", err)
		}
		src.Write(data)
	}
	all := src.String()
	for name := range krateScrollNames {
		if name == "default" {
			if !strings.Contains(all, "export { default }") {
				t.Errorf("@krate/scroll has no default export")
			}
			continue
		}
		listed := regexp.MustCompile(`export\s+(?:const\s+` + name + `\b|(?:type\s+)?\{[^}]*\b` + name + `\b[^}]*\})`)
		if !listed.MatchString(all) {
			t.Errorf("@krate/scroll does not export %s", name)
		}
	}
}
