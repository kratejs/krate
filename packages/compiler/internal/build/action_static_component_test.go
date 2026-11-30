package build

import (
	"encoding/json"
	"html"
	"io"
	"net/http"
	"os"
	"path/filepath"
	"regexp"
	"strings"
	"testing"
)

var actionFormTag = regexp.MustCompile(`<form[^>]*>`)

// staticActionProject has a server action reached from components without
// state: imported into the component, passed as a prop, passed through two
// components, and passed from a layout, on static, ISR and async pages.
func staticActionProject(t *testing.T) (*Builder, string) {
	t.Helper()
	pages := map[string]string{}
	for _, mode := range []struct{ dir, head, async string }{
		{"static", "", ""},
		{"isr", "export const revalidate = 60;\n", ""},
		{"ssr", "", "async "},
	} {
		for name, body := range map[string]string{
			"imported": `import { ImportedForm } from "../../components/ImportedForm";
` + mode.head + `export default ` + mode.async + `function Page() { return <main><ImportedForm /></main>; }`,
			"prop": `import { Widget } from "../../components/Widget";
import { save } from "../../actions/rows";
` + mode.head + `export default ` + mode.async + `function Page() { return <main><Widget action={save} /></main>; }`,
			"nested": `import { Shell } from "../../components/Shell";
import { save } from "../../actions/rows";
` + mode.head + `export default ` + mode.async + `function Page() { return <main><Shell act={save} /></main>; }`,
		} {
			pages["src/pages/"+mode.dir+"/"+name+".tsx"] = body
		}
	}
	files := map[string]string{
		"src/actions/rows.ts": `"use server";
export async function save(form: FormData) { return { saved: String(form.get("row")) }; }`,
		"src/components/ImportedForm.tsx": `import { save } from "../actions/rows";
export function ImportedForm() {
  return <form action={save}><input name="row" /><button formAction={save}>Save</button></form>;
}`,
		"src/components/Widget.tsx": `export function Widget({ action }: { action: (f: FormData) => Promise<unknown> }) {
  return <form action={action}><input name="row" /><button>Save</button></form>;
}`,
		"src/components/Shell.tsx": `import { Widget } from "./Widget";
export function Shell({ act }: { act: (f: FormData) => Promise<unknown> }) {
  return <section><Widget action={act} /></section>;
}`,
		"src/pages/lay/_layout.tsx": `import { Widget } from "../../components/Widget";
import { save } from "../../actions/rows";
export default function Layout({ children }: { children: any }) {
  return <div>{children}<footer><Widget action={save} /></footer></div>;
}`,
		"src/pages/lay/index.tsx": `export default function Page() { return <main>home</main>; }`,
	}
	for k, v := range pages {
		files[k] = v
	}
	return scProject(t, files)
}

// checkActionForm asserts the page renders exactly one form whose action is
// the server action endpoint, posted and marked for the runtime, and returns
// the endpoint.
func checkActionForm(t *testing.T, name, page string) string {
	t.Helper()
	tags := actionFormTag.FindAllString(page, -1)
	if len(tags) != 1 {
		t.Errorf("%s: want one form, got %v\n%s", name, tags, page)
		return ""
	}
	tag := tags[0]
	m := regexp.MustCompile(`action="?(/__krate/action/[A-Za-z0-9]+)`).FindStringSubmatch(tag)
	if m == nil || !regexp.MustCompile(`method="?post`).MatchString(tag) || !strings.Contains(tag, "data-krate-action") {
		t.Errorf("%s: want the action endpoint with method=post and data-krate-action, got %s", name, tag)
		return ""
	}
	return html.UnescapeString(m[1])
}

// TestServerActionInStaticComponent: an action imported into a component
// without state (KR8352 before) or passed to one as a prop, directly, through
// two components or from a layout, renders the same native POST form as an
// action used in the page itself.
func TestServerActionInStaticComponent(t *testing.T) {
	t.Parallel()
	b, root := staticActionProject(t)
	if err := b.BuildAll(); err != nil {
		t.Fatalf("BuildAll: %v", err)
	}
	for _, p := range []string{"static/imported", "static/prop", "static/nested", "isr/imported", "isr/prop", "isr/nested", "lay"} {
		data, err := os.ReadFile(filepath.Join(root, "dist", filepath.FromSlash(p), "index.html"))
		if err != nil {
			t.Fatal(err)
		}
		checkActionForm(t, p, string(data))
		if p == "static/imported" && !regexp.MustCompile(`<button formaction="?/__krate/action/[A-Za-z0-9]+"? data-krate-action formmethod="?post`).Match(data) {
			t.Errorf("formAction on a button: want formaction, data-krate-action and formmethod=post\n%s", data)
		}
	}

	// Under a base path the endpoint carries it, imported or passed down.
	b, root = staticActionProject(t)
	b.Cfg.BasePath = "/app"
	if err := b.BuildAll(); err != nil {
		t.Fatalf("BuildAll with basePath: %v", err)
	}
	for _, p := range []string{"static/imported", "static/prop", "static/nested"} {
		data, err := os.ReadFile(filepath.Join(root, "dist", filepath.FromSlash(p), "index.html"))
		if err != nil {
			t.Fatal(err)
		}
		if !regexp.MustCompile(`<form action="?/app/__krate/action/[A-Za-z0-9]+"? data-krate-action method="?post`).Match(data) {
			t.Errorf("%s with basePath: %s", p, actionFormTag.FindString(string(data)))
		}
	}
}

// TestServerActionInStaticComponentServed serves the same project: async
// pages render the form per request, and a POST to every rendered endpoint
// reaches the action.
func TestServerActionInStaticComponentServed(t *testing.T) {
	t.Parallel()
	b, root := staticActionProject(t)
	e2eEnv(t)
	if err := linkRuntimePackage(t, filepath.Join(root, "node_modules", "@krate")); err != nil {
		t.Fatal(err)
	}
	if err := b.BuildAll(); err != nil {
		t.Fatalf("BuildAll: %v", err)
	}
	base, err := startKrateServer(t, root, b.Cfg)
	if err != nil {
		t.Fatalf("serve: %v", err)
	}
	for _, p := range []string{"static/prop", "static/imported", "isr/prop", "lay", "ssr/imported", "ssr/prop", "ssr/nested"} {
		status, _, page := getBody(t, base+"/"+p+"/")
		if status != 200 {
			t.Errorf("%s: status %d\n%s", p, status, page)
			continue
		}
		u := checkActionForm(t, p, page)
		if u == "" {
			continue
		}
		req, _ := http.NewRequest(http.MethodPost, base+u, strings.NewReader("row="+strings.ReplaceAll(p, "/", "-")))
		req.Header.Set("Content-Type", "application/x-www-form-urlencoded")
		req.Header.Set("X-Krate-Action", "fetch")
		req.Header.Set("Accept", "application/json")
		res, err := http.DefaultClient.Do(req)
		if err != nil {
			t.Fatal(err)
		}
		body, _ := io.ReadAll(res.Body)
		res.Body.Close()
		var env struct {
			Result struct {
				Saved string `json:"saved"`
			} `json:"result"`
		}
		_ = json.Unmarshal(body, &env)
		if res.StatusCode != 200 || env.Result.Saved != strings.ReplaceAll(p, "/", "-") {
			t.Errorf("%s: the POST did not reach the action: %d %s", p, res.StatusCode, body)
		}
	}
}
