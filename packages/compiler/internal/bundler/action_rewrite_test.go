package bundler

import (
	"errors"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/kratejs/krate/packages/compiler/internal/astprint"
	"github.com/kratejs/krate/packages/compiler/internal/diag"
)

func TestRewriteActionImports(t *testing.T) {
	root := t.TempDir()
	actionPath := filepath.Join(root, "src", "actions.ts")
	pagePath := filepath.Join(root, "src", "pages", "index.tsx")
	writeActionFile(t, actionPath, `"use server"; export async function saveTodo() {}`)
	writeActionFile(t, pagePath, `import { saveTodo as save } from "../actions";
export default function Page() {
  return <form action={save}><button>Save</button></form>;
}`)

	b := New(root)
	b.SetActionModules(map[string]map[string]string{
		filepath.Clean(actionPath): {"saveTodo": "a123"},
	})
	b.SetActionBasePath("/base")
	bundle, err := b.Bundle(pagePath)
	if err != nil {
		t.Fatal(err)
	}
	if got := bundle.ActionImports["save"]; got != "/base/__krate/action/a123" {
		t.Fatalf("action URL = %q", got)
	}
	var out strings.Builder
	for _, mod := range bundle.Modules {
		if mod.Path == actionPath {
			t.Fatal("action module must not enter the page bundle")
		}
		if mod.Program != nil {
			out.WriteString(astprint.Print(mod.Program))
		}
	}
	src := out.String()
	if strings.Contains(src, `from "../actions"`) {
		t.Fatalf("action import was not removed:\n%s", src)
	}
	if !strings.Contains(src, `__krateAction("a123")`) {
		t.Fatalf("missing client action proxy:\n%s", src)
	}
}

func writeActionFile(t *testing.T, path, content string) {
	t.Helper()
	if err := os.MkdirAll(filepath.Dir(path), 0755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(path, []byte(content), 0644); err != nil {
		t.Fatal(err)
	}
}

func TestActionModuleTypeImport(t *testing.T) {
	root := t.TempDir()
	actionPath := filepath.Join(root, "src", "actions.ts")
	writeActionFile(t, actionPath, `"use server";
export type RowState = { ok: boolean };
export async function saveRow() {}`)
	newBundler := func() *Bundler {
		b := New(root)
		b.SetActionModules(map[string]map[string]string{
			filepath.Clean(actionPath): {"saveRow": "a1"},
		})
		return b
	}

	// Used only as a type, the binding is erased like tsc does.
	form := filepath.Join(root, "src", "pages", "form.tsx")
	writeActionFile(t, form, `import { saveRow, RowState } from "../actions";
const initial: RowState = { ok: false };
export default function Form() {
  return <form action={saveRow}>{String(initial.ok)}</form>;
}`)
	if _, err := newBundler().Bundle(form); err != nil {
		t.Fatalf("type-only import of a server action module failed: %v", err)
	}

	// A JS module keeps the binding; the hint names the type.
	js := filepath.Join(root, "src", "pages", "plain.jsx")
	writeActionFile(t, js, `import { saveRow, RowState } from "../actions";
export default function Plain() {
  return <form action={saveRow}>{String(RowState)}</form>;
}`)
	_, err := newBundler().Bundle(js)
	var d diag.Diagnostic
	if !errors.As(err, &d) || d.Code != diag.CodeActionImportMissing || !strings.Contains(d.Hint, "import type { RowState }") {
		t.Fatalf("want KR7006 with an import type hint, got %v (hint %q)", err, d.Hint)
	}
}
