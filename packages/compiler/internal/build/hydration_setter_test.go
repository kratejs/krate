package build

import "testing"

func TestHydrationSetterBeforeLocalHelper(t *testing.T) {
	t.Parallel()
	runHeadless(t, `
		import { createSignal } from '@krate/runtime';
		function Counter() {
			const [count, update] = createSignal(0);
			const makeClick = write => () => write(n => n + 1);
			const click = makeClick(update);
			return <button onClick={click}>{count()}</button>;
		}
		export default function Page() {
			return <main><Counter /><Counter /></main>;
		}
	`, `
const buttons = win.document.querySelectorAll("button");
if (buttons.length !== 2) fail("missing counters");
buttons[0].click();
buttons[0].click();
buttons[1].click();
await new Promise(resolve => setTimeout(resolve, 25));
const text = Array.from(buttons, el => el.textContent.trim()).join(",");
if (text !== "2,1") fail("expected independent setters, got " + text);
`)
}

// A setter dependency orders initialization, but must not turn a handler
// factory into a reactive read that recreates its closure on every click.
func TestHydrationSetterFactoryKeepsState(t *testing.T) {
	t.Parallel()
	runHeadlessMode(t, `
		import { createSignal } from '@krate/runtime';
		export default function Page() {
			const [count, update] = createSignal(0);
			const makeClick = () => {
				let next = 0;
				return () => update(++next);
			};
			const once = makeClick();
			return <main><button onClick={makeClick()}>{count()}</button><button onClick={once}>Reset</button></main>;
		}
	`, `
const [counter, reset] = win.document.querySelectorAll("button");
counter.click();
counter.click();
await new Promise(resolve => setTimeout(resolve, 25));
if (counter.textContent.trim() !== "2") fail("event factory recreated: " + counter.textContent);
reset.click();
await new Promise(resolve => setTimeout(resolve, 25));
if (counter.textContent.trim() !== "1") fail("missing local factory: " + counter.textContent);
`, true)
}
