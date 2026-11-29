package build

import (
	"path/filepath"
	"strings"
	"testing"
)

// iconFactoryFixture writes a stand-in for lucide-react: icons made by a
// factory function, which Krate cannot compile into a layout.
func iconFactoryFixture(t *testing.T, root string) {
	t.Helper()
	writeProjectFile(t, root, "node_modules/factory-icons/package.json", `{"name":"factory-icons","version":"1.0.0","main":"index.js","peerDependencies":{"react":"*"}}`)
	writeProjectFile(t, root, "node_modules/factory-icons/index.js", `
		import { forwardRef, createElement } from 'react';
		const createIcon = (name, paths) => {
			const Icon = forwardRef((props, ref) => createElement('svg', { ref, className: 'icon icon-' + name + (props.className ? ' ' + props.className : '') }, paths.map((d) => createElement('path', { d, key: d }))));
			Icon.displayName = name;
			return Icon;
		};
		export const MenuIcon = createIcon('menu', ['M4 12h16']);
	`)
}

// TestLayoutRendersFactoryIcon: an icon a layout cannot compile (KR8030 in a
// layout before) runs as an island, as the same icon does in a page.
func TestLayoutRendersFactoryIcon(t *testing.T) {
	t.Parallel()
	for _, directive := range []string{"", "'use client';\n"} {
		root := t.TempDir()
		cfg := setupIslandProject(t, root, true)
		iconFactoryFixture(t, root)
		writeProjectFile(t, root, "src/pages/dash/_layout.tsx", directive+`
			import { useState } from 'react';
			import { MenuIcon } from 'factory-icons';
			export default function Layout({ children }) {
				const [open, setOpen] = useState(false);
				return <div id="shell"><button onClick={() => setOpen(!open)}><MenuIcon className="h-6" /> {open ? 'open' : 'closed'}</button>{children}</div>;
			}
		`)
		writeProjectFile(t, root, "src/pages/dash/index.tsx", `export default function Page() { return <h1>dash page</h1>; }`)
		out, err := captureBuild(New(root, cfg))
		if err != nil {
			t.Fatalf("%q: BuildAll: %v\n%s", directive, err, out)
		}
		html := readBuilt(t, filepath.Join(cfg.OutDir, "dash", "index.html"))
		for _, want := range []string{`id="shell"`, `class="icon icon-menu h-6"`, `<h1>dash page</h1>`} {
			if !strings.Contains(html, want) {
				t.Errorf("%q: page is missing %q:\n%s", directive, want, html)
			}
		}
	}
}
