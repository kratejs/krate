package renderer

import (
	"strings"
	"testing"
)

// A component the runtime renders (a list row here) gets its elements from
// h(), not from server markup: `ref={el}` on a plain variable must still
// assign the element, as kbindRef does when the component hydrates. A const
// or an initialized variable holds a callback or a {current} object and is
// passed through.
func TestRuntimeComponentAssignsRefVariables(t *testing.T) {
	_, _, js := buildTreeDecorated(t, `import { createSignal, onMount } from "@krate/runtime";
function Row(props) {
  let el;
  const cb = (node) => console.log(node);
  let box = { current: null };
  onMount(() => console.log(el, box));
  return <li ref={el}><b ref={cb}>{props.n}</b><i ref={box} /></li>;
}
export default function Page() {
  const [items, setItems] = createSignal([1, 2]);
  return <ul onClick={() => setItems([...items(), 3])}>{items().map((n) => <Row key={n} n={n} />)}</ul>;
}`)
	at := strings.Index(js, "function Row(")
	if at < 0 {
		t.Fatalf("Row is not declared for the list:\n%s", js)
	}
	row := js[at:]
	mustContain(t, "row", row, "el = __v", "ref:cb", "ref:box")
	mustNotContain(t, "row", row, "ref:el", "cb = __v", "box = __v")
}
