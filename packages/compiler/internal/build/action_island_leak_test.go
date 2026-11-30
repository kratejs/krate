package build

import (
	"encoding/json"
	"io/fs"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
)

// actionLeakMarker is a string only server action code contains.
const actionLeakMarker = "SERVER_ONLY_MARKER_7f2c"

// actionIslandLeakFixture writes pages whose islands bundle project modules
// for Preact (they render a React package component) next to server actions:
//
//   - /import: a "use client" component imports an action from a "use server"
//     module.
//   - /prop: a sync page passes an imported action as a prop to such a
//     component, and /ns passes one of a namespace import.
//   - /inline: a sync layout renders a server component with an inline
//     "use server" form action; /inlinepage renders it from a page.
func actionIslandLeakFixture(t *testing.T, root string) {
	t.Helper()
	writeProjectFile(t, root, "node_modules/fake-icons/package.json", `{"name":"fake-icons","version":"1.0.0","main":"index.js","peerDependencies":{"react":"*"}}`)
	writeProjectFile(t, root, "node_modules/fake-icons/index.js", `
		import { jsx } from 'react/jsx-runtime';
		export function KeyIcon(props) { return jsx('svg', { className: props.className, 'data-icon': 'key' }); }
	`)
	writeProjectFile(t, root, "src/lib/secret.ts", `
		export const SECRET = '`+actionLeakMarker+`';
		export async function signOut() { console.log(SECRET); }
	`)
	writeProjectFile(t, root, "src/lib/actions.ts", `
		'use server';
		import { SECRET } from './secret';
		import { redirect } from '@krate/runtime/server';
		export async function login(_prev: string | undefined, fd: FormData) {
			return String(fd.get('pw')) === SECRET ? 'ok' : 'bad:' + String(fd.get('pw'));
		}
		export async function leave(fd: FormData) {
			if (String(fd.get('pw')) === SECRET) console.log('match');
			redirect('/done?n=' + encodeURIComponent(String(fd.get('pw'))));
		}
	`)
	writeProjectFile(t, root, "src/lib/import-form.tsx", `
		'use client';
		import { useActionState } from 'react';
		import { KeyIcon } from 'fake-icons';
		import { login } from './actions';
		export default function ImportForm() {
			const [msg, act] = useActionState(login, undefined);
			return <form action={act}><KeyIcon className="k" /><input name="pw" defaultValue="x" /><button id="import-go">go</button>{msg && <p id="import-status">{msg}</p>}</form>;
		}
	`)
	writeProjectFile(t, root, "src/lib/prop-form.tsx", `
		'use client';
		import { useActionState } from 'react';
		import { KeyIcon } from 'fake-icons';
		type Act = (p: string | undefined, fd: FormData) => Promise<string>;
		export default function PropForm({ id, action }: { id: string; action: Act }) {
			const [msg, act] = useActionState(action, undefined);
			return <form action={act}><KeyIcon className="k" /><input name="pw" defaultValue="x" /><button id={id + '-go'}>go</button>{msg && <p id={id + '-status'}>{msg}</p>}</form>;
		}
	`)
	writeProjectFile(t, root, "src/lib/sidenav.tsx", `
		import { KeyIcon } from 'fake-icons';
		import { signOut } from './secret';
		import { redirect } from '@krate/runtime/server';
		export default function SideNav() {
			return (
				<form action={async () => { 'use server'; await signOut(); redirect('/done?n=out'); }}>
					<button id="inline-go"><KeyIcon className="k" />Sign out</button>
				</form>
			);
		}
	`)
	writeProjectFile(t, root, "src/pages/import.tsx", `
		import ImportForm from '../lib/import-form';
		export default function Page() { return <main><ImportForm /></main>; }
	`)
	writeProjectFile(t, root, "src/pages/prop.tsx", `
		import PropForm from '../lib/prop-form';
		import { login } from '../lib/actions';
		export default function Page() { return <main><PropForm id="prop" action={login} /></main>; }
	`)
	writeProjectFile(t, root, "src/pages/ns.tsx", `
		import PropForm from '../lib/prop-form';
		import * as acts from '../lib/actions';
		export default function Page() { return <main><PropForm id="ns" action={acts.login} /></main>; }
	`)
	writeProjectFile(t, root, "src/pages/inline/_layout.tsx", `
		import SideNav from '../../lib/sidenav';
		export default function Layout({ children }: { children: any }) { return <div><SideNav />{children}</div>; }
	`)
	writeProjectFile(t, root, "src/pages/inline/index.tsx", `
		export default function Page() { return <main id="inline-home">home</main>; }
	`)
	writeProjectFile(t, root, "src/pages/inlinepage.tsx", `
		import SideNav from '../lib/sidenav';
		export default function Page() { return <main><SideNav /></main>; }
	`)
	writeProjectFile(t, root, "src/pages/done.tsx", `
		export default function Done() { return <main><h1 id="done">done</h1></main>; }
	`)
}

// TestIslandBundlesKeepServerActionsOnServer: islands that bundle project
// modules import server actions through proxies, an action prop reaches the
// island's server render, and no action body (nor what only it imports)
// appears in any built file.
func TestIslandBundlesKeepServerActionsOnServer(t *testing.T) {
	t.Parallel()
	root := t.TempDir()
	cfg := setupIslandProject(t, root, true)
	ensureRuntimeDist(t)
	if err := linkRuntimePackage(t, filepath.Join(root, "node_modules", "@krate")); err != nil {
		t.Fatal(err)
	}
	actionIslandLeakFixture(t, root)
	out, err := captureBuild(New(root, cfg))
	if err != nil {
		t.Fatalf("BuildAll: %v\n%s", err, out)
	}
	if strings.Contains(out, "KR8008") || strings.Contains(out, "is not defined") {
		t.Fatalf("an island failed its server render:\n%s", out)
	}
	_ = filepath.WalkDir(cfg.OutDir, func(path string, d fs.DirEntry, err error) error {
		if err != nil || d.IsDir() || strings.HasSuffix(path, ".br") || strings.HasSuffix(path, ".gz") {
			return err
		}
		if data, _ := os.ReadFile(path); strings.Contains(string(data), actionLeakMarker) {
			t.Errorf("server action code reached %s", path)
		}
		return nil
	})

	data, err := os.ReadFile(actionManifestPath(root))
	if err != nil {
		t.Fatal(err)
	}
	var m actionManifest
	if err := json.Unmarshal(data, &m); err != nil {
		t.Fatal(err)
	}
	ids := map[string]string{}
	for _, a := range m.Actions {
		ids[a.Source+"#"+a.Export] = a.ID
	}
	code := islandCode(t, cfg.OutDir)
	for _, key := range []string{"src/lib/actions.ts#login", "src/lib/sidenav.tsx#inline_0"} {
		id := ids[key]
		if id == "" {
			t.Fatalf("no action %s in the manifest: %v", key, ids)
		}
		if !strings.Contains(code, id) {
			t.Errorf("the island chunks do not call action %s (%s) through a proxy", key, id)
		}
	}
	for _, page := range []string{"import", "prop", "ns", "inlinepage", "inline"} {
		html := readBuilt(t, filepath.Join(cfg.OutDir, page, "index.html"))
		if !strings.Contains(html, "data-krate-island-ssr") || !strings.Contains(html, `data-icon="key"`) {
			t.Errorf("/%s: want a server-rendered island with the icon:\n%s", page, html)
		}
		// The inline action renders as its endpoint, so the form posts
		// without JavaScript.
		if strings.HasPrefix(page, "inline") && !strings.Contains(html, `action="/__krate/action/`+ids["src/lib/sidenav.tsx#inline_0"]+`" method="post" data-krate-action`) {
			t.Errorf("/%s: the form must post to the inline action:\n%s", page, html)
		}
	}
}

// TestIslandInlineActionWithCapturesIsAnError: an inline action in a module
// that runs as an island cannot seal the component values it closes over, so
// the build says so instead of shipping them.
func TestIslandInlineActionWithCapturesIsAnError(t *testing.T) {
	t.Parallel()
	root := t.TempDir()
	cfg := setupIslandProject(t, root, true)
	writeProjectFile(t, root, "node_modules/fake-icons/package.json", `{"name":"fake-icons","version":"1.0.0","main":"index.js","peerDependencies":{"react":"*"}}`)
	writeProjectFile(t, root, "node_modules/fake-icons/index.js", `
		import { jsx } from 'react/jsx-runtime';
		export function KeyIcon() { return jsx('svg', {}); }
	`)
	writeProjectFile(t, root, "src/lib/nav.tsx", `
		import { KeyIcon } from 'fake-icons';
		export default function Nav({ user }: { user: string }) {
			return <form action={async () => { 'use server'; console.log(user); }}><button><KeyIcon /></button></form>;
		}
	`)
	writeProjectFile(t, root, "src/pages/index.tsx", `
		import Nav from '../lib/nav';
		export const dynamic = 'force-dynamic';
		export default function Page() { return <main><Nav user="ada" /></main>; }
	`)
	out, err := captureBuild(New(root, cfg))
	if err == nil {
		t.Fatalf("want a build error for a capturing inline action in an island:\n%s", out)
	}
	msg := out + err.Error()
	if !strings.Contains(msg, "uses user from the component") || !strings.Contains(msg, "KR") {
		t.Fatalf("want the capture diagnostic, got:\n%s", msg)
	}
}

// TestBrowserIslandServerActions submits the forms of the islands of
// actionIslandLeakFixture: each action runs on the server through its proxy.
func TestBrowserIslandServerActions(t *testing.T) {
	t.Parallel()
	browser := strings.ToLower(strings.TrimSpace(os.Getenv("KRATE_BROWSER")))
	if browser == "" {
		t.Skip("set KRATE_BROWSER=chromium|firefox|webkit to run browser checks")
	}
	if !canStopInProcessServer {
		t.Skip("the in-process server needs a unix host")
	}
	ensureRuntimeDist(t)
	if _, err := exec.LookPath("node"); err != nil {
		requireE2E(t, "node is not installed")
	}
	if err := exec.Command("node", "-e", "require.resolve('playwright')").Run(); err != nil {
		requireE2E(t, "playwright is not installed (run pnpm install)")
	}
	root := t.TempDir()
	cfg := setupIslandProject(t, root, true)
	if err := linkRuntimePackage(t, filepath.Join(root, "node_modules", "@krate")); err != nil {
		t.Fatal(err)
	}
	actionIslandLeakFixture(t, root)
	if out, err := captureBuild(New(root, cfg)); err != nil {
		t.Fatalf("BuildAll: %v\n%s", err, out)
	}
	base, err := startKrateServer(t, root, cfg)
	if err != nil {
		t.Fatalf("serve: %v", err)
	}
	script, err := filepath.Abs(filepath.Join("testdata", "action_island_leak.mjs"))
	if err != nil {
		t.Fatal(err)
	}
	out, err := exec.Command("node", script, base, browser).CombinedOutput()
	if err != nil {
		if strings.Contains(string(out), "Executable doesn't exist") || strings.Contains(string(out), "Cannot find module") {
			requireE2E(t, "browser unavailable: %s", out)
		}
		t.Fatalf("island action e2e failed: %v\n%s", err, out)
	}
	lines := strings.Split(strings.TrimSpace(string(out)), "\n")
	var got struct {
		Import     string   `json:"import"`
		Prop       string   `json:"prop"`
		NS         string   `json:"ns"`
		InlinePage string   `json:"inlinepage"`
		Inline     string   `json:"inline"`
		Errors     []string `json:"errors"`
	}
	if err := json.Unmarshal([]byte(lines[len(lines)-1]), &got); err != nil {
		t.Fatalf("bad output: %v\n%s", err, out)
	}
	if got.Import != "bad:ada-import" || got.Prop != "bad:ada-prop" || got.NS != "bad:ada-ns" ||
		got.InlinePage != "/done/?n=out" || got.Inline != "/done/?n=out" || len(got.Errors) != 0 {
		t.Fatalf("got %+v\n%s", got, out)
	}
}
