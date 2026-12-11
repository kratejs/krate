package build

import (
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
)

// hookJSXLocalFiles hold a control that keeps its markup, with an onMount
// hook component inside, in a local: returned bare, or passed as the children
// of a wrapper component, and rendered from a page or from another component.
var hookJSXLocalFiles = map[string]string{
	"src/ui/control.tsx": `import { onMount } from '@krate/runtime';
function Mount(props: { id: string }) {
  onMount(function () {
    var el = document.querySelector('[data-probe="' + props.id + '"]');
    if (el) el.textContent = "mounted";
  });
  return null;
}
function Field(props: { id: string; label?: string; children?: any }) {
  return <div class="field"><label for={props.id}>{props.label}</label><div class="field__control">{props.children}</div></div>;
}
export function Control(props: { id: string; label?: string; value?: number }) {
  var value = props.value ?? 0;
  var control = (
    <div class="control" style={"--v:" + value}>
      <input id={props.id} value={String(value)} />
      <span data-probe={props.id}>static</span>
      <Mount id={props.id} />
    </div>
  );
  if (!props.label) return control;
  return <Field id={props.id} label={props.label}>{control}</Field>;
}`,
	"src/pages/index.tsx": `import { Control } from '../ui/control';
function Section() { return <section><Control id="nested" label="Members" value={8} /><Control id="bare" value={2} /></section>; }
export default function P() { return <main><Control id="page" label="Seats" value={3} /><Section /></main>; }`,
}

// TestBrowserHookInJSXLocalHydrates: the onMount hook runs in every shape.
// It was dropped (no script at all) when the local was returned bare or
// passed as a wrapper's children, which rendered the hook's markup as text.
func TestBrowserHookInJSXLocalHydrates(t *testing.T) {
	t.Parallel()
	browser := strings.ToLower(strings.TrimSpace(os.Getenv("KRATE_BROWSER")))
	if browser == "" {
		t.Skip("set KRATE_BROWSER=chromium|firefox|webkit to run browser checks")
	}
	ensureRuntimeDist(t)
	if err := exec.Command("node", "-e", "require.resolve('playwright')").Run(); err != nil {
		requireE2E(t, "playwright is not installed (run pnpm install)")
	}
	if !canStopInProcessServer {
		t.Skip("in-process server needs a unix host")
	}
	b, root := scProject(t, hookJSXLocalFiles)
	if err := linkRuntimePackage(t, filepath.Join(root, "node_modules", "@krate")); err != nil {
		t.Fatal(err)
	}
	if out, err := captureBuild(b); err != nil {
		t.Fatalf("BuildAll: %v\n%s", err, out)
	}
	base, err := startKrateServer(t, root, b.Cfg)
	if err != nil {
		t.Fatalf("serve: %v", err)
	}
	res := runProbes(t, browser, base+"/")
	for _, id := range []string{"page", "nested", "bare"} {
		if res.Before[id] != "mounted" {
			t.Errorf("hook of %q did not run: %+v", id, res)
		}
	}
	if len(res.Errors) > 0 {
		t.Errorf("page errors: %v", res.Errors)
	}
}
