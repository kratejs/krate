package mcp

import (
	"strings"
	"testing"
)

// client:* directives only defer compiled package islands (KR8012), so
// why_hydrated must not suggest them for a Krate component.
func TestWhyHydratedDoesNotSuggestClientDirectivesForKrateComponents(t *testing.T) {
	svc := newTestService(t, map[string]string{
		"src/components/Toggle.tsx": `import { createSignal } from '@krate/runtime';
export default function Toggle() {
  const [on, setOn] = createSignal(false);
  return <button onClick={() => setOn(!on())}>{on() ? 'on' : 'off'}</button>;
}
`,
		"src/pages/index.tsx": `import Toggle from '../components/Toggle';
export default function Home() { return <Toggle />; }
`,
	})
	out, _ := invoke(t, svc, "why_hydrated", map[string]any{"route": "/"})
	tips := strs(list(t, out, "suggestions"))
	if len(tips) == 0 {
		t.Fatalf("no suggestions: %v", out)
	}
	for _, tip := range tips {
		if strings.Contains(tip, "src/components/Toggle.tsx") && strings.Contains(tip, "to defer its hydration") {
			t.Fatalf("suggests a client directive for a Krate component: %q", tip)
		}
	}
	if !strings.Contains(strings.Join(tips, "\n"), "KR8012") {
		t.Fatalf("suggestions do not explain that client:* does not apply: %v", tips)
	}
}
