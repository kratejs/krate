package build

import (
	"strings"
	"testing"
)

// A context value held in a local (`const group = NavCtx.useContext()`) in a
// component given component children folds when the provider's value is
// known at build time: the page ships no script.
func TestConstantContextLocalStaysStatic(t *testing.T) {
	t.Parallel()
	html, js := buildPageJS(t, map[string]string{
		"src/pages/index.tsx": `import { createContext } from '@krate/runtime';
const NavCtx = createContext({ current: "" });
function Nav(props: { current: string; children?: any }) {
  return <NavCtx.Provider value={{ current: props.current }}><nav>{props.children}</nav></NavCtx.Provider>;
}
function NavItem(props: { href: string; children?: any }) {
  const group = NavCtx.useContext();
  return <a href={props.href} class={group.current === props.href ? "on" : "off"} aria-current={group.current === props.href ? "page" : undefined}>{props.children}</a>;
}
function Badge() { return <b>new</b>; }
export default function P() {
  return <main><Nav current="/b"><NavItem href="/a">A</NavItem><NavItem href="/b"><Badge /> B</NavItem></Nav></main>;
}`,
	})
	if js != "" || strings.Contains(html, "<script") {
		t.Fatalf("page must ship no script:\nHTML:\n%s\nJS:\n%s", html, js)
	}
	for _, want := range []string{`<a href="/a" class="off">A</a>`, `<a href="/b" class="on" aria-current="page"><b>new</b> B</a>`} {
		if !strings.Contains(html, want) {
			t.Errorf("missing %s:\n%s", want, html)
		}
	}
}
