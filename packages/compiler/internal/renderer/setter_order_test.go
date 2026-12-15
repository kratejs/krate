package renderer

import (
	"strings"
	"testing"
)

func TestSetterDependencyOrder(t *testing.T) {
	js := emitHydration(t, `
		import { createSignal } from '@krate/runtime';
		function Counter() {
			const seed = [0].map(update => update).map(alias => alias)[0];
			const [count, update] = createSignal(seed);
			const makeClick = write => () => write(n => n + 1);
			const alias = update;
			const click = makeClick(alias);
			return <button onClick={click}>{count()}</button>;
		}
		export default function Page() {
			return <main><Counter/><Counter/></main>;
		}`, false, "")
	// The map parameter shadows the setter. The seed must stay before
	// createSignal, while the alias and its consumer must follow it.
	for range 2 {
		for _, want := range []string{"var seed=", "[count,update]=createSignal(seed)", "var alias=update", "var click=makeClick(alias)"} {
			_, rest, ok := strings.Cut(js, want)
			if !ok {
				t.Fatalf("expected %q next in hydration:\n%s", want, js)
			}
			js = rest
		}
	}
}
