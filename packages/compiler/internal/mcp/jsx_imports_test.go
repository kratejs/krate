package mcp

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestJSXEditSideEffectImports(t *testing.T) {
	t.Parallel()
	const page = "src/pages/index.tsx"
	const src = "'use client';\r\n'import setup';\r\nexport default function Page() {\r\n  return <main />;\r\n}\r\n"
	svc := newTestService(t, map[string]string{page: src})
	css := map[string]any{"from": "./screen.css"}
	op := map[string]any{"op": "insert", "position": "lastChild", "jsx": "<b />", "imports": []any{css, css}}
	args := map[string]any{"file": page, "line": 4, "col": 10, "ops": []any{op, op}, "includeSources": true}
	want := strings.Replace(src, "export default", "import \"./screen.css\";\r\nexport default", 1)
	want = strings.Replace(want, "<main />", "<main><b /><b /></main>", 1)
	for _, apply := range []bool{false, true} {
		args["apply"] = apply
		res, msg, failed := jsxCall(t, svc, "jsx_edit", args)
		if failed {
			t.Fatal(msg)
		}
		got, err := os.ReadFile(filepath.Join(svc.root, page))
		if err != nil {
			t.Fatal(err)
		}
		if !apply {
			if string(got) != src {
				t.Fatal("dry run changed source")
			}
			if proposed := res["sources"].(map[string]any)[page]; proposed != want {
				t.Errorf("dry run proposed %q, want %q", proposed, want)
			}
		} else if string(got) != want {
			t.Fatalf("applied %q, want %q", got, want)
		}
	}
}

func TestJSXEditRejectsConflictingImports(t *testing.T) {
	t.Parallel()
	const page = "src/pages/index.tsx"
	for _, setup := range []string{
		`import { Other as Card } from "./other"; export default function Page() {`,
		`import type { Card } from "./other"; export default function Page() {`,
		`import { type Other as Card } from "./other"; export default function Page() {`,
		`import Card from "./other"; export default function Page() {`,
		`import * as Card from "./other"; export default function Page() {`,
		`export const Card = 1; export default function Page() {`,
		`function Card() {} export default function Page() {`,
		`export default function Page() { const Card = 1;`,
		`export default function Page({Card}) {`,
		`import {Card} from "./new"; export default function Page(Card) {`,
	} {
		t.Run(setup, func(t *testing.T) {
			src := setup + "\n  return <main />;\n}\n"
			svc := newTestService(t, map[string]string{page: src})
			op := map[string]any{"op": "insert", "position": "lastChild", "jsx": "<Card />", "imports": []any{map[string]any{"from": "./new", "names": []string{"Card"}}}}
			for _, apply := range []bool{false, true} {
				res, msg, failed := jsxCall(t, svc, "jsx_edit", map[string]any{
					"file": page, "line": 2, "col": 10, "ops": []any{op}, "apply": apply, "includeSources": true,
				})
				if !failed || !strings.Contains(msg, "Card") || res["sources"] != nil {
					t.Errorf("conflicting import, apply=%t: %s", apply, msg)
				}
				if got, err := os.ReadFile(filepath.Join(svc.root, page)); err != nil || string(got) != src {
					t.Fatalf("changed source: %v\n%s", err, got)
				}
			}
		})
	}
}

func TestJSXEditReusesMatchingImports(t *testing.T) {
	t.Parallel()
	const page = "src/pages/index.tsx"
	const src = `import { Card // keep
} from "./cards"; // components
function Other(Card) { return <Card />; }
export default function Page() {
  return <main />;
}
`
	svc := newTestService(t, map[string]string{page: src})
	items := map[string]any{"from": "./cards", "names": []string{"Card", "Badge"}}
	op := map[string]any{"op": "insert", "position": "lastChild", "jsx": "<Card><Badge /></Card>", "imports": []any{items, items, map[string]any{"from": "./screen.css"}}}
	_, msg, failed := jsxCall(t, svc, "jsx_edit", map[string]any{"file": page, "line": 5, "col": 10, "ops": []any{op}, "apply": true})
	if failed {
		t.Fatal(msg)
	}
	want := strings.Replace(src, "Card // keep", "Card, Badge // keep", 1)
	want = strings.Replace(want, "// components\n", "// components\nimport \"./screen.css\";\n", 1)
	want = strings.Replace(want, "<main />", "<main><Card><Badge /></Card></main>", 1)
	if got, err := os.ReadFile(filepath.Join(svc.root, page)); err != nil || string(got) != want {
		t.Fatalf("applied %q, want %q: %v", got, want, err)
	}
}

func TestJSXEditRefusesTwoImportsWithSameLocal(t *testing.T) {
	t.Parallel()
	const page = "src/pages/index.tsx"
	const src = "export default function Page() {\n  return <main />;\n}\n"
	svc := newTestService(t, map[string]string{page: src})
	op := map[string]any{"op": "insert", "position": "lastChild", "jsx": "<Card />", "imports": []any{
		map[string]any{"from": "./a", "names": []string{"Card"}},
		map[string]any{"from": "./b", "default": "Card"},
	}}
	_, msg, failed := jsxCall(t, svc, "jsx_edit", map[string]any{"file": page, "line": 2, "col": 10, "ops": []any{op}, "apply": true})
	if !failed || !strings.Contains(msg, "Card") {
		t.Errorf("conflicting imports: %s", msg)
	}
	if got, err := os.ReadFile(filepath.Join(svc.root, page)); err != nil || string(got) != src {
		t.Fatalf("changed source: %v\n%s", err, got)
	}
}
