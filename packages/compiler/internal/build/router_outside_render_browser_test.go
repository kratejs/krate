package build

import (
	"encoding/json"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"

	"github.com/kratejs/krate/packages/compiler/internal/migrate"
)

// TestRouterReadOutsideRenderInIsland: the migrated next/router fields read
// outside render (an effect, a handler, a deps array) in an island that
// imports a React package, and a dependency's next/navigation usePathname
// returns a string in the browser.
func TestRouterReadOutsideRenderInIsland(t *testing.T) {
	t.Parallel()
	browser := strings.ToLower(strings.TrimSpace(os.Getenv("KRATE_BROWSER")))
	if browser == "" {
		t.Skip("set KRATE_BROWSER=chromium|firefox|webkit to run the router browser test")
	}
	if !canStopInProcessServer {
		t.Skip("in-process server needs a unix host")
	}
	ensureRuntimeDist(t)
	if err := exec.Command("node", "-e", "require.resolve('playwright')").Run(); err != nil {
		requireE2E(t, "playwright is not installed (run pnpm install)")
	}
	b, root := scProject(t, map[string]string{
		"src/migrated/next-router.ts": migrate.NextRouterHelperSource(),
		"src/components/Probe.tsx": `"use client";
import { useRouter } from "../migrated/next-router";
import { Group } from "fake-group";
import { PathLabel } from "fake-nav";
import { useEffect, useState } from "react";
export default function Probe() {
  const router = useRouter();
  const [msg, setMsg] = useState("init");
  const [changes, setChanges] = useState(0);
  useEffect(() => {
    setMsg("x=" + String(router.query.x) + " as=" + router.asPath + " p=" + router.pathname);
  }, []);
  useEffect(() => {
    setChanges((n) => n + 1);
  }, [router.query]);
  return <Group><p id="msg">{msg}</p><p id="stable">{"effects=" + changes}</p><PathLabel /><button id="go" onClick={() => router.push("/other")}>go</button></Group>;
}`,
		"src/pages/index.tsx": `import Probe from "../components/Probe";
export default function Home() { return <main><Probe /></main>; }`,
		"src/pages/other.tsx": `import Probe from "../components/Probe";
export default function Other() { return <main><Probe /></main>; }`,
		"node_modules/fake-group/package.json": `{"name":"fake-group","version":"1.0.0","main":"index.js","peerDependencies":{"react":"*"}}`,
		"node_modules/fake-group/index.js": `import React from "react";
export function Group(props) { return React.createElement("div", null, props.children); }`,
		"node_modules/fake-nav/package.json": `{"name":"fake-nav","version":"1.0.0","type":"module","main":"index.js","peerDependencies":{"react":"*","next":"*"}}`,
		"node_modules/fake-nav/index.js": `import React from "react";
import { usePathname } from "next/navigation";
export function PathLabel() {
  const p = usePathname();
  return React.createElement("p", { id: "dep" }, "dep=" + (p.startsWith("/") ? p : "bad"));
}`,
		"node_modules/next/package.json":  `{"name":"next","version":"15.0.0","exports":{"./navigation":"./navigation.js"}}`,
		"node_modules/next/navigation.js": `throw new Error("invariant expected app router to be mounted");`,
	})
	withPreact(t, root)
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
	script, err := filepath.Abs(filepath.Join("testdata", "router_outside_render.mjs"))
	if err != nil {
		t.Fatal(err)
	}
	out, err := exec.Command("node", script, base, browser).CombinedOutput()
	if err != nil {
		if strings.Contains(string(out), "Executable doesn't exist") {
			requireE2E(t, "%s browser is not installed: %s", browser, out)
		}
		t.Fatalf("browser script failed: %v\n%s", err, out)
	}
	var res struct {
		Msg, Path1, Stable string
		Errors             []string
	}
	lines := strings.Split(strings.TrimSpace(string(out)), "\n")
	if err := json.Unmarshal([]byte(lines[len(lines)-1]), &res); err != nil {
		t.Fatalf("parsing browser output: %v\n%s", err, out)
	}
	// One run per mount, plus at most one for the query change: a query object
	// with a new identity on every read would keep the effect looping.
	if res.Msg != "x=1 as=/?x=1 p=/" || res.Path1 != "dep=/" || (res.Stable != "effects=1" && res.Stable != "effects=2") || len(res.Errors) > 0 {
		t.Fatalf("unexpected browser result: %+v", res)
	}
}
