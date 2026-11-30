package build

import (
	"regexp"
	"strings"
	"testing"
)

// A component with an event-handler attribute is built for hydration. JSX it
// holds in a local, or receives as a prop, still renders at build time.

func TestJSXVarLocalRendersInHandlerElement(t *testing.T) {
	t.Parallel()
	html, js := buildPageJS(t, map[string]string{
		"src/pages/index.tsx": `function C(props: { children?: any; onClick?: any }) {
  var inner = <><span>{props.children}</span></>;
  return <button onClick={props.onClick}>{inner}</button>;
}
export default function P() {
  return <main><C>label</C></main>;
}`,
	})
	if !strings.Contains(html, "<button><span>label</span></button>") {
		t.Fatalf("JSX local not rendered:\n%s", html)
	}
	if js != "" || hasHydrationScript(html) {
		t.Errorf("no handler is passed, so the page needs no script:\n%s", js)
	}
}

func TestJSXVarLocalRedeclaredStaysClient(t *testing.T) {
	t.Parallel()
	html, _ := buildPageJS(t, map[string]string{
		"src/pages/index.tsx": `import { createSignal } from '@krate/runtime';
function C(props: { children?: any; big?: boolean }) {
  const [n, setN] = createSignal(0);
  var inner = <span>{props.children}</span>;
  if (props.big) { var inner = <b>{props.children}</b>; }
  return <button onClick={() => setN(n() + 1)}>{inner}{n()}</button>;
}
export default function P() {
  return <main><C big>label</C></main>;
}`,
	})
	if strings.Contains(html, "<span>label</span>") {
		t.Fatalf("a var declared twice must not fold to its first value:\n%s", html)
	}
}

func TestJSXPropGuardRendersBesideHandler(t *testing.T) {
	t.Parallel()
	html, js := buildPageJS(t, map[string]string{
		"src/pages/index.tsx": `function D(props: { icon?: any; onChange?: (e: Event) => void }) {
  return (
    <label>
      <input type="checkbox" onChange={props.onChange} />
      <span>{props.icon ? <i>{props.icon}</i> : null}</span>
    </label>
  );
}
export default function P() {
  return <main><D icon={<em>icon</em>} /><D /></main>;
}`,
	})
	if !regexp.MustCompile(`<span><i>(<!--k:\w+-->)?<em>icon</em>`).MatchString(html) {
		t.Fatalf("JSX prop under a guard not rendered:\n%s", html)
	}
	if strings.Contains(html, "<template") || strings.Count(html, "<i>") != 1 {
		t.Errorf("the guard must fold at build time for both instances:\n%s", html)
	}
	if js != "" || hasHydrationScript(html) {
		t.Errorf("no handler is passed, so the page needs no script:\n%s", js)
	}
}
