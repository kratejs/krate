package bundler

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/kratejs/krate/packages/compiler/internal/astprint"
)

// A module that imports neither React nor a router hook but calls a hook of a
// module that does reads the hook result through krateHook, like a React
// caller. A caller of a Krate-native hook is left as written.
func TestCallerOfReactLoweredHookIsLowered(t *testing.T) {
	dir := writeModules(t, map[string]string{
		"nav.ts": `import { usePathname, useSearchParams } from '@krate/runtime';
export function useNav() {
  const pathname = usePathname();
  const search = useSearchParams();
  return { asPath: pathname + '?' + search.toString() };
}`,
		"relay.ts": `import { useNav } from './nav';
export function useRelay() { const nav = useNav(); return { asPath: nav.asPath }; }`,
		"native.ts": `import { createSignal } from '@krate/runtime';
export function useToggle() {
  const [on, setOn] = createSignal(false);
  return { on, toggle: () => setOn(!on()) };
}`,
		"page.tsx": `import { useRelay } from './relay';
import { useToggle } from './native';
export default function Page() {
  const nav = useRelay();
  const { on, toggle } = useToggle();
  return <main onClick={toggle}>{nav.asPath}{on() ? 'on' : 'off'}</main>;
}`,
		"plain.tsx": `import { useToggle } from './native';
export default function Plain() {
  const { on, toggle } = useToggle();
  return <main onClick={toggle}>{on() ? 'on' : 'off'}</main>;
}`,
	})
	bundle, err := New(dir).Bundle(filepath.Join(dir, "page.tsx"))
	if err != nil {
		t.Fatal(err)
	}
	page := astprint.Print(moduleNamed(t, bundle, "page.tsx").Program)
	if !strings.Contains(page, "krateHook(useRelay())") {
		t.Errorf("the page reads the relayed hook raw:\n%s", page)
	}
	relay := astprint.Print(moduleNamed(t, bundle, "relay.ts").Program)
	if !strings.Contains(relay, "krateHook(useNav())") {
		t.Errorf("the relay hook reads the hook raw:\n%s", relay)
	}

	plainBundle, err := New(dir).Bundle(filepath.Join(dir, "plain.tsx"))
	if err != nil {
		t.Fatal(err)
	}
	if plain := astprint.Print(moduleNamed(t, plainBundle, "plain.tsx").Program); strings.Contains(plain, "krateHook") {
		t.Errorf("a caller of a Krate-native hook was lowered:\n%s", plain)
	}
}

// A cached caller is parsed again when the module of its hook starts or stops
// importing React.
func TestCachedHookCallerFollowsHookModule(t *testing.T) {
	dir := writeModules(t, map[string]string{
		"hook.ts":  "export function useLabel() { return { text: 'x' }; }\n",
		"comp.tsx": "import { useLabel } from './hook';\nexport function Comp() { const l = useLabel(); return <p>{l.text}</p>; }\n",
		"page.tsx": "import { Comp } from './comp';\nexport default function P() { return <Comp />; }\n",
	})
	cache := NewModuleCache()
	build := func() string {
		b := New(dir)
		b.SetModuleCache(cache)
		bundle, err := b.Bundle(filepath.Join(dir, "page.tsx"))
		if err != nil {
			t.Fatal(err)
		}
		return astprint.Print(moduleNamed(t, bundle, "comp.tsx").Program)
	}
	if out := build(); strings.Contains(out, "krateHook") {
		t.Fatalf("native hook caller lowered:\n%s", out)
	}
	hook := filepath.Join(dir, "hook.ts")
	src := "import { usePathname } from '@krate/runtime';\nexport function useLabel() { const p = usePathname(); return { text: p }; }\n"
	if err := os.WriteFile(hook, []byte(src), 0o644); err != nil {
		t.Fatal(err)
	}
	later := time.Now().Add(2 * time.Second)
	if err := os.Chtimes(hook, later, later); err != nil {
		t.Fatal(err)
	}
	if out := build(); !strings.Contains(out, "krateHook(useLabel())") {
		t.Errorf("cached caller kept the old lowering:\n%s", out)
	}
}
