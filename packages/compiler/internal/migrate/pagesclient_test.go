package migrate

import (
	"strings"
	"testing"
)

func TestPagesRouterHookComponentsGetUseClient(t *testing.T) {
	rep := scanGaps(t, map[string]string{
		"package.json":           `{"dependencies":{"next":"15.0.0","react":"19.0.0"}}`,
		"pages/index.tsx":        "import Shell from '../components/shell';\nimport Widget from '../components/widget';\nimport { loadRows } from '../lib/rows';\nexport default function Home() { return <Shell><Widget rows={loadRows()} /></Shell>; }\n",
		"components/shell.tsx":   "export default function Shell({ children }: any) { return <main>{children}</main>; }\n",
		"components/widget.tsx":  "// counts rows\nimport { useState } from 'react';\nimport { useCart } from './cart';\nexport default function Widget({ rows }: any) { const [n, setN] = useState(rows.length); useCart(); return <button onClick={() => setN(n + 1)}>{n}</button>; }\n",
		"components/cart.ts":     "import { useContext, createContext } from 'react';\nconst C = createContext(null);\nexport function useCart() { return useContext(C); }\n",
		"components/already.tsx": "'use client';\nimport { useEffect } from 'react';\nexport default function A() { useEffect(() => {}, []); return <i />; }\n",
		"pages/other.tsx":        "import A from '../components/already';\nexport default function O() { return <A />; }\n",
		"lib/rows.ts":            "export const loadRows = () => [1, 2];\n",
	})
	widget := findPlan(rep, "components/widget.tsx")
	if widget == nil || !strings.HasPrefix(string(widget.Content), "\"use client\";\n// counts rows\n") {
		t.Fatalf("a hook component must get \"use client\" first: %+v", widget)
	}
	if f := findPlan(rep, "components/shell.tsx"); f != nil && strings.Contains(string(f.Content), "use client") {
		t.Errorf("a component without hooks stays a server component:\n%s", f.Content)
	}
	if f := findPlan(rep, "components/cart.ts"); f != nil && strings.Contains(string(f.Content), "use client") {
		t.Errorf("a hooks module without JSX is not a component:\n%s", f.Content)
	}
	if f := findPlan(rep, "components/already.tsx"); f != nil && strings.Count(string(f.Content), "use client") != 1 {
		t.Errorf("the directive was added twice:\n%s", f.Content)
	}
	found := false
	for _, s := range rep.Info {
		if strings.Contains(s, "Pages Router: added \"use client\" to 1 component") {
			found = true
		}
	}
	if !found {
		t.Errorf("the plan does not say what it added: %q", rep.Info)
	}
}

func TestAppRouterModulesKeepTheirDirectives(t *testing.T) {
	rep := scanGaps(t, map[string]string{
		"package.json":          `{"dependencies":{"next":"15.0.0"}}`,
		"app/page.tsx":          "import Widget from '../components/widget';\nexport default function P() { return <Widget />; }\n",
		"components/widget.tsx": "import { useState } from 'react';\nexport default function Widget() { const [n] = useState(0); return <b>{n}</b>; }\n",
	})
	if f := findPlan(rep, "components/widget.tsx"); f != nil && strings.Contains(string(f.Content), "use client") {
		t.Errorf("an App Router module must not be marked by the Pages Router rule:\n%s", f.Content)
	}
}
