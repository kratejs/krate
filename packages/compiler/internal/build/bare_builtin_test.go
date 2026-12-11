package build

import (
	"strings"
	"testing"
)

// A bare Node built-in name (crypto, path) is the built-in, as in Node, not a
// missing npm package.
func TestBareNodeBuiltinImportBuilds(t *testing.T) {
	t.Parallel()
	html, _, err := buildKrateProject(t, map[string]string{
		"src/lib/util.ts": "import crypto from 'crypto';\nimport { join } from 'path';\n" +
			"export function greet() { return 'hello'; }\n" +
			"export function digest(s: string) { return crypto.createHash('sha1').update(join('a', s)).digest('hex'); }\n",
		"src/pages/index.tsx": "import { greet } from '../lib/util';\nexport default function Home() { return <h1>{greet()}</h1>; }\n",
	})
	if err != nil {
		t.Fatalf("BuildAll: %v", err)
	}
	if !strings.Contains(html, "hello") {
		t.Errorf("page did not render:\n%s", html)
	}
}

func TestBareNodeBuiltinInClientCodeIsReported(t *testing.T) {
	t.Parallel()
	_, _, err := buildKrateProject(t, map[string]string{
		"src/pages/index.tsx": "import { createSignal } from '@krate/runtime';\nimport { readFileSync } from 'fs';\n" +
			"export default function Home() { const [s, set] = createSignal(''); return <button onClick={() => set(String(readFileSync('x')))}>{s()}</button>; }\n",
	})
	if err == nil || !strings.Contains(err.Error(), "Node built-ins do not exist in the browser") {
		t.Fatalf("want a client-code built-in diagnostic, got %v", err)
	}
	if strings.Contains(err.Error(), "pnpm add") {
		t.Errorf("must not suggest installing a built-in: %v", err)
	}
}
