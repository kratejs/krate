package build

import (
	"os"
	"path/filepath"
	"regexp"
	"strings"
	"testing"

	"github.com/kratejs/krate/packages/compiler/internal/config"
)

// buildActionsFixture builds a temp project with one "use server" module and
// the given page, returning the page HTML and its hydration JS.
func buildActionsFixture(t *testing.T, page string) (string, string) {
	t.Helper()
	root := t.TempDir()
	writeActionTestFile(t, filepath.Join(root, "src", "actions", "todos.ts"), `"use server";
export async function addTodo(prev: string[], fd: FormData) { return [...prev, String(fd.get("title"))]; }
export async function save(fd: FormData) { return { ok: true }; }
`)
	writeActionTestFile(t, filepath.Join(root, "src", "pages", "index.tsx"), page)
	cfg := config.Default()
	cfg.PagesDir = filepath.Join(root, "src", "pages")
	cfg.OutDir = filepath.Join(root, "dist")
	cfg.Minify = false
	b := New(root, cfg)
	if err := b.prepareActions(); err != nil {
		t.Fatal(err)
	}
	if err := b.BuildAll(); err != nil {
		t.Fatal(err)
	}
	html, err := os.ReadFile(filepath.Join(cfg.OutDir, "index.html"))
	if err != nil {
		t.Fatal(err)
	}
	var js strings.Builder
	matches, _ := filepath.Glob(filepath.Join(cfg.OutDir, "index.*.js"))
	for _, m := range matches {
		data, _ := os.ReadFile(m)
		js.Write(data)
	}
	return string(html), js.String()
}

func TestReactActionFormsCompile(t *testing.T) {
	t.Parallel()
	html, js := buildActionsFixture(t, `import { useActionState, useOptimistic } from "react";
import { useFormStatus } from "react-dom";
import { addTodo, save } from "../actions/todos";

function Submit() {
  const { pending } = useFormStatus();
  return <button type="submit" disabled={pending}>{pending ? "Saving" : "Save"}</button>;
}

export default function Page() {
  const [todos, formAction, isPending] = useActionState(addTodo, ["first"], "/todos");
  const [shown, addShown] = useOptimistic(todos, (s, t) => [...s, t]);
  const local = async (fd: FormData) => { addShown(String(fd.get("title"))); };
  return <main>
    <form action={formAction} data-testid="state"><input name="title" /><Submit /></form>
    <form action={local} data-testid="local"><button>Go</button></form>
    <form data-testid="plain" action={save}><button>Save</button></form>
    <form data-testid="fa"><button formAction={async () => {}}>FA</button></form>
    <p>{shown.length} {isPending ? "pending" : "idle"}</p>
  </main>;
}
`)
	// useActionState around a server action keeps a native POST target with
	// the initial state as the leading argument and the permalink as return.
	stateForm := regexp.MustCompile(`<form[^>]*data-testid="state"[^>]*>`).FindString(html)
	for _, want := range []string{`action="/__krate/action/`, `__krate_args=%5B%5B%22first%22%5D%5D`, `__krate_return=%2Ftodos`, `data-krate-action`, `method="post"`} {
		if !strings.Contains(stateForm, want) {
			t.Fatalf("state form missing %q: %s\n%s", want, stateForm, html)
		}
	}
	// A client function action has no native target.
	localForm := regexp.MustCompile(`<form[^>]*data-testid="local"[^>]*>`).FindString(html)
	if strings.Contains(localForm, "action=") || strings.Contains(localForm, "data-krate-action") {
		t.Fatalf("client function action must not render an action attribute: %s", localForm)
	}
	plain := regexp.MustCompile(`<form[^>]*data-testid="plain"[^>]*>`).FindString(html)
	if !strings.Contains(plain, `action="/__krate/action/`) || strings.Contains(plain, "__krate_args") {
		t.Fatalf("plain server action form: %s", plain)
	}
	if strings.Contains(html, `formaction=`) {
		t.Fatalf("client formAction must not render: %s", html)
	}
	if !strings.Contains(html, ">1<") {
		t.Fatalf("optimistic initial length should render 1:\n%s", html)
	}
	for _, want := range []string{
		"__krateActionState(addTodo",
		"__krateOptimistic(",
		"__krateBindFormAction(el,function(){return (formAction);})",
		"__krateBindFormAction(el,function(){return (local);})",
		"__krateFormStatusMount(el",
		"createSignal(todos())",
	} {
		if !strings.Contains(js, want) {
			t.Fatalf("hydration JS missing %q:\n%s", want, js)
		}
	}
	// Slot ids stay unique after a component child (Submit) inside a form.
	ids := regexp.MustCompile(`data-k="(k:[^"]+)"`).FindAllStringSubmatch(html, -1)
	seen := map[string]bool{}
	for _, m := range ids {
		if seen[m[1]] {
			t.Fatalf("duplicate slot id %s:\n%s", m[1], html)
		}
		seen[m[1]] = true
	}
}

// A "use client" form that imports a React package is a Preact island. Its
// server render keeps the native POST target of a useActionState form, so it
// works before hydration and without JavaScript.
func TestReactPackageIslandActionStateForm(t *testing.T) {
	t.Parallel()
	ensureRuntimeDist(t)
	root := t.TempDir()
	writeActionTestFile(t, filepath.Join(root, "src", "actions", "auth.ts"), `"use server";
export async function authenticate(prev: string | undefined, fd: FormData) { return String(fd.get("pw")); }
`)
	writeActionTestFile(t, filepath.Join(root, "node_modules", "fake-icons", "package.json"), `{"name":"fake-icons","version":"1.0.0","main":"index.js","peerDependencies":{"react":">=18"}}`)
	writeActionTestFile(t, filepath.Join(root, "node_modules", "fake-icons", "index.js"), `const React = require("react");
exports.KeyIcon = function KeyIcon(props) { return React.createElement("svg", props); };
`)
	writeActionTestFile(t, filepath.Join(root, "src", "login.tsx"), `"use client";
import { useActionState } from "react";
import { KeyIcon } from "fake-icons";
import { authenticate } from "./actions/auth";

export default function Login() {
  const [msg, formAction, pending] = useActionState(authenticate, undefined, "/login");
  return <form action={formAction} data-testid="login"><KeyIcon className="k" /><input name="pw" /><button disabled={pending}>Go</button><p>{msg}</p></form>;
}
`)
	writeActionTestFile(t, filepath.Join(root, "src", "pages", "index.tsx"), `import Login from "../login";
export default function Page() { return <main><Login /></main>; }
`)
	if err := linkRuntimePackage(t, filepath.Join(root, "node_modules", "@krate")); err != nil {
		t.Fatal(err)
	}
	withPreact(t, root)
	cfg := config.Default()
	cfg.PagesDir = filepath.Join(root, "src", "pages")
	cfg.OutDir = filepath.Join(root, "dist")
	b := New(root, cfg)
	if err := b.prepareActions(); err != nil {
		t.Fatal(err)
	}
	if err := b.BuildAll(); err != nil {
		t.Fatal(err)
	}
	data, err := os.ReadFile(filepath.Join(cfg.OutDir, "index.html"))
	if err != nil {
		t.Fatal(err)
	}
	html := string(data)
	form := regexp.MustCompile(`<form[^>]*data-testid=login[^>]*>`).FindString(html)
	for _, want := range []string{`action="/__krate/action/`, `__krate_args=%5Bnull%5D`, `__krate_return=%2Flogin`, `method=post`} {
		if !strings.Contains(form, want) {
			t.Fatalf("island form missing %q: %q\n%s", want, form, html)
		}
	}
}
