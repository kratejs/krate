package build

import (
	"strings"
	"testing"
)

// TestModuleConstantCallingModuleFunction checks that a module constant whose
// initializer calls a function of the module folds at build time, in the page
// module and when imported from another module, and that calls that change
// module state see each other's changes.
func TestModuleConstantCallingModuleFunction(t *testing.T) {
	t.Parallel()
	html, js := buildPageJS(t, map[string]string{
		"src/components/data.ts": `function dbl(i: number) { return i * 2; }
export const IMPORTED = Array.from({ length: 3 }, (_, i) => dbl(i));`,
		"src/components/show.tsx": `export function Show(props: { items: number[] }) { return <i>{props.items.join(",")}</i>; }`,
		"src/pages/index.tsx": `import { IMPORTED } from '../components/data';
import { Show } from '../components/show';
function sq(i: number) { return i * i; }
const VIA_FN = Array.from({ length: 3 }, (_, i) => sq(i + 1));
const VIA_IIFE = (() => { const out: number[] = []; for (let i = 0; i < 3; i++) out.push(sq(i)); return out; })();
let seq = 0;
function next() { return ++seq; }
const A = next();
const B = next();
export default function Page() {
  return <main><p id="f">{VIA_FN.join(",")}</p><p id="l">{VIA_IIFE.join(",")}</p><Show items={IMPORTED} /><p id="s">{A + "," + B}</p></main>;
}`,
	})
	for _, want := range []string{`<p id="f">1,4,9</p>`, `<p id="l">0,1,4</p>`, `<i>0,2,4</i>`, `<p id="s">1,2</p>`} {
		if !strings.Contains(html, want) {
			t.Errorf("missing %s in:\n%s", want, html)
		}
	}
	if js != "" {
		t.Errorf("a page with no state should ship no script:\n%s", js)
	}
}
