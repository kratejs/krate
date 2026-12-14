package mcp

import (
	"encoding/json"
	"os"
	"path/filepath"
	"regexp"
	"strconv"
	"strings"
	"testing"

	"github.com/kratejs/krate/packages/compiler/internal/build"
	"github.com/kratejs/krate/packages/compiler/internal/config"
)

const jsxToolsPage = `import { Card } from "../components/Card";
export default function Home() {
  const items = ["a", "b"];
  return (
    <section class="home">
      <h1 class="title">Hello</h1>
      <Card title="x" />
      <ul>{items.map((i) => <li>{i}</li>)}</ul>
    </section>
  );
}
`

const jsxToolsCard = `export function Card({ title }: { title: string; tone?: "a" | "b" }) {
  return <article class="card"><h2>{title}</h2></article>;
}
`

func jsxCall(t *testing.T, svc *Service, name string, args map[string]any) (map[string]any, string, bool) {
	t.Helper()
	resp := serve(t, svc, call(name, args))[0]
	result, _ := resp["result"].(map[string]any)
	if result == nil {
		t.Fatalf("%s: no result: %v", name, resp)
	}
	text := toolText(t, resp)
	isErr, _ := result["isError"].(bool)
	sc, _ := result["structuredContent"].(map[string]any)
	return sc, text, isErr
}

func TestJSXInspectAndEdit(t *testing.T) {
	t.Parallel()
	svc := newTestService(t, map[string]string{
		"src/pages/index.tsx":     jsxToolsPage,
		"src/components/Card.tsx": jsxToolsCard,
	})
	sc, text, isErr := jsxCall(t, svc, "jsx_inspect", map[string]any{"file": "src/pages/index.tsx", "line": 6, "col": 7})
	if isErr {
		t.Fatal(text)
	}
	if sc["tag"] != "h1" || sc["className"].(map[string]any)["tokens"].([]any)[0] != "title" || sc["component"].(map[string]any)["name"] != "Home" {
		t.Errorf("inspect: %s", text)
	}
	sha, _ := sc["sha256"].(string)

	ops := []any{
		map[string]any{"op": "setStyle", "set": map[string]any{"color": "red"}},
		map[string]any{"op": "setText", "index": 0, "text": "Hi & bye"},
	}
	_, text, isErr = jsxCall(t, svc, "jsx_edit", map[string]any{"file": "src/pages/index.tsx", "line": 6, "col": 7, "ops": ops, "expectedSha256": sha})
	if isErr || !strings.Contains(text, "Dry run") || !strings.Contains(text, `+      <h1 class="title" style={{ color: "red" }}>Hi &amp; bye</h1>`) {
		t.Fatalf("dry run: %s", text)
	}
	if data, _ := os.ReadFile(filepath.Join(svc.root, "src/pages/index.tsx")); string(data) != jsxToolsPage {
		t.Fatal("a dry run wrote the file")
	}
	sc, text, isErr = jsxCall(t, svc, "jsx_edit", map[string]any{"file": "src/pages/index.tsx", "line": 6, "col": 7, "ops": ops, "apply": true})
	if isErr || sc["applied"] != true {
		t.Fatalf("apply: %s", text)
	}
	data, _ := os.ReadFile(filepath.Join(svc.root, "src/pages/index.tsx"))
	if !strings.Contains(string(data), `<h1 class="title" style={{ color: "red" }}>Hi &amp; bye</h1>`) {
		t.Fatalf("applied file:\n%s", data)
	}
	// The old hash no longer matches.
	if _, text, isErr = jsxCall(t, svc, "jsx_edit", map[string]any{"file": "src/pages/index.tsx", "line": 6, "col": 7, "ops": ops, "expectedSha256": sha}); !isErr || !strings.Contains(text, "changed since") {
		t.Errorf("stale hash: %s", text)
	}
	if _, text, isErr = jsxCall(t, svc, "undo", nil); isErr {
		t.Fatalf("undo: %s", text)
	}
	if data, _ := os.ReadFile(filepath.Join(svc.root, "src/pages/index.tsx")); string(data) != jsxToolsPage {
		t.Fatalf("undo left:\n%s", data)
	}

	// Errors are tool errors, not protocol errors.
	for _, c := range []struct {
		args map[string]any
		want string
	}{
		{map[string]any{"file": "src/pages/index.tsx", "line": 6, "col": 8, "ops": ops}, "no JSX element starts"},
		{map[string]any{"file": "../outside.tsx", "line": 1, "col": 1, "ops": ops}, "outside the project"},
		{map[string]any{"file": "src/pages/index.tsx", "line": 8, "col": 29, "ops": []any{map[string]any{"op": "move", "after": map[string]any{"line": 6, "col": 7}}}}, ".map callback"},
		{map[string]any{"file": "src/pages/index.tsx", "line": 6, "col": 7, "ops": []any{map[string]any{"op": "extractComponent", "name": "T", "path": "../x.tsx"}}}, "project-relative"},
	} {
		if _, text, isErr := jsxCall(t, svc, "jsx_edit", c.args); !isErr || !strings.Contains(text, c.want) {
			t.Errorf("%v: %s", c.args, text)
		}
	}

	// extractComponent writes a second file in the same transaction.
	_, text, isErr = jsxCall(t, svc, "jsx_edit", map[string]any{"file": "src/pages/index.tsx", "line": 6, "col": 7, "apply": true,
		"ops": []any{map[string]any{"op": "extractComponent", "name": "Title", "path": "src/components/Title.tsx"}}})
	if isErr {
		t.Fatal(text)
	}
	if got, _ := os.ReadFile(filepath.Join(svc.root, "src/components/Title.tsx")); !strings.Contains(string(got), "export function Title()") {
		t.Errorf("new component:\n%s", got)
	}
	if got, _ := os.ReadFile(filepath.Join(svc.root, "src/pages/index.tsx")); !strings.Contains(string(got), `import { Title } from "../components/Title";`) || !strings.Contains(string(got), "<Title />") {
		t.Errorf("page after extract:\n%s", got)
	}
	if _, text, isErr = jsxCall(t, svc, "undo", nil); isErr {
		t.Fatalf("undo: %s", text)
	}
	if _, err := os.Stat(filepath.Join(svc.root, "src/components/Title.tsx")); !os.IsNotExist(err) {
		t.Error("undo kept the extracted file")
	}

	sc, text, isErr = jsxCall(t, svc, "list_components", nil)
	if isErr {
		t.Fatal(text)
	}
	comps, _ := sc["components"].([]any)
	if len(comps) != 1 {
		t.Fatalf("components: %s", text)
	}
	card := comps[0].(map[string]any)
	if card["name"] != "Card" || card["usages"].(float64) != 1 || len(card["props"].([]any)) != 2 {
		t.Errorf("Card: %s", text)
	}
	if sc, _, _ = jsxCall(t, svc, "list_components", map[string]any{"pages": true}); len(sc["components"].([]any)) != 2 {
		t.Errorf("with pages: %v", sc)
	}
}

func TestJSXToolsOutsideCoreProfile(t *testing.T) {
	t.Parallel()
	svc := newTestService(t, map[string]string{"src/pages/index.tsx": jsxToolsPage})
	resp := serve(t, svc, `{"jsonrpc":"2.0","id":1,"method":"tools/list"}`)[0]
	raw, _ := json.Marshal(resp)
	for _, name := range []string{"jsx_inspect", "jsx_edit", "list_components"} {
		if strings.Contains(string(raw), `"name":"`+name+`"`) {
			t.Errorf("%s is listed in the core profile", name)
		}
	}
	// Unlisted tools stay callable by name.
	if _, text, isErr := jsxCall(t, svc, "jsx_inspect", map[string]any{"file": "src/pages/index.tsx", "line": 5, "col": 5}); isErr {
		t.Error(text)
	}
}

var srcAttrRe = regexp.MustCompile(`<([a-z][a-z0-9-]*)\b[^>]*?\bdata-krate-src="?([^"\s>]+)"?`)

// TestJSXInspectAtRenderedLocations builds the project in dev mode with
// source locations and feeds every data-krate-src of the page to
// jsx_inspect: each names an element with the same tag.
func TestJSXInspectAtRenderedLocations(t *testing.T) {
	t.Parallel()
	files := map[string]string{
		"src/pages/_layout.tsx":   "export default function Layout({ children }: any) {\n  return <main class=\"shell\">{children}</main>;\n}\n",
		"src/pages/index.tsx":     jsxToolsPage,
		"src/components/Card.tsx": jsxToolsCard,
	}
	svc := newTestService(t, files)
	cfg := config.Default()
	cfg.Resolve(svc.root)
	cfg.PagesDir = filepath.Join(svc.root, "src", "pages")
	cfg.OutDir = filepath.Join(svc.root, "dist")
	b := build.New(svc.root, cfg)
	b.DevMode = true
	b.SourceLocations = true
	if err := b.BuildAll(); err != nil {
		t.Fatalf("BuildAll: %v", err)
	}
	html, err := os.ReadFile(filepath.Join(cfg.OutDir, "index.html"))
	if err != nil {
		t.Fatal(err)
	}
	matches := srcAttrRe.FindAllStringSubmatch(string(html), -1)
	if len(matches) < 7 {
		t.Fatalf("too few locations (%d) in\n%s", len(matches), html)
	}
	for _, m := range matches {
		tag, loc := m[1], m[2]
		i := strings.LastIndexByte(loc, ':')
		j := strings.LastIndexByte(loc[:i], ':')
		line, _ := strconv.Atoi(loc[j+1 : i])
		col, _ := strconv.Atoi(loc[i+1:])
		sc, text, isErr := jsxCall(t, svc, "jsx_inspect", map[string]any{"file": loc[:j], "line": line, "col": col})
		if isErr {
			t.Errorf("%s (<%s>): %s", loc, tag, text)
			continue
		}
		if sc["tag"] != tag {
			t.Errorf("%s: rendered <%s>, source <%v>", loc, tag, sc["tag"])
		}
	}
}

func TestJSXEditOptInDryRunSources(t *testing.T) {
	t.Parallel()
	const page, component = "src/pages/index.tsx", "src/components/Title.tsx"
	source := strings.TrimSuffix(strings.ReplaceAll(jsxToolsPage, "\n", "\r\n"), "\r\n")
	svc := newTestService(t, map[string]string{page: source})
	args := map[string]any{
		"file": page, "line": 6, "col": 7, "expectedSha256": hashString(source),
		"ops": []any{map[string]any{"op": "extractComponent", "name": "Title", "path": component}},
	}
	normal, text, failed := jsxCall(t, svc, "jsx_edit", args)
	if failed || normal["sources"] != nil {
		t.Fatalf("normal dry run: %s", text)
	}
	args["includeSources"] = true
	args["expectedSha256"] = hashString(source + "newer")
	if res, msg, failed := jsxCall(t, svc, "jsx_edit", args); !failed || !strings.Contains(msg, "changed since") || res["sources"] != nil {
		t.Fatalf("stale source accepted: %s", msg)
	}
	args["expectedSha256"] = hashString(source)
	planned, msg, failed := jsxCall(t, svc, "jsx_edit", args)
	if failed || planned["applied"] != false || planned["diff"] != normal["diff"] || msg != text {
		t.Fatalf("dry run changed existing response: %s", msg)
	}
	sources, ok := planned["sources"].(map[string]any)
	if !ok || len(sources) != 2 || sources[page] == nil || sources[component] == nil {
		t.Fatalf("incomplete source plan: %v", sources)
	}
	if b, err := os.ReadFile(filepath.Join(svc.root, page)); err != nil || string(b) != source {
		t.Fatalf("dry run wrote the page: %v", err)
	}
	if _, err := os.Stat(filepath.Join(svc.root, component)); !os.IsNotExist(err) {
		t.Fatalf("dry run created the component: %v", err)
	}
	args["apply"] = true
	applied, msg, failed := jsxCall(t, svc, "jsx_edit", args)
	if failed || applied["applied"] != true || applied["sources"] != nil {
		t.Fatalf("apply changed: %s", msg)
	}
	for _, name := range []string{page, component} {
		b, err := os.ReadFile(filepath.Join(svc.root, name))
		if err != nil || string(b) != sources[name] {
			t.Fatalf("planned %s differed from applied bytes: %v", name, err)
		}
	}
}

func TestJSXSourcePlanHonorsPolicy(t *testing.T) {
	const page, component = "src/pages/index.tsx", "src/components/Title.tsx"
	for _, policy := range []string{
		`{"maxBatchFiles":1}`,
		`{"maxFileBytes":50}`,
		`{"readOnly":["src/components/Title.tsx"]}`,
		`{"redact":["Hello"]}`,
	} {
		t.Run(policy, func(t *testing.T) {
			svc := newTestService(t, map[string]string{page: jsxToolsPage, ".krate/mcp.json": policy})
			plan, msg, failed := jsxCall(t, svc, "jsx_edit", map[string]any{
				"file": page, "line": 6, "col": 7, "includeSources": true,
				"ops": []any{map[string]any{"op": "extractComponent", "name": "Title", "path": component}},
			})
			if !failed || plan["sources"] != nil || msg == "" {
				t.Fatalf("policy did not prevent an unsafe plan: %s", msg)
			}
			if _, err := os.Stat(filepath.Join(svc.root, component)); !os.IsNotExist(err) {
				t.Fatalf("refused extraction touched the target: %v", err)
			}
		})
	}
}
