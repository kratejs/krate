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

// A component that reads a context and provides it again to its children
// (a depth counter) renders the depth each level sees.
func TestNestedSelfProvidingContextDepth(t *testing.T) {
	t.Parallel()
	html, _ := buildPageJS(t, map[string]string{
		"src/pages/index.tsx": `import { createContext, useContext } from "react";
const Depth = createContext(0);
function Level(props: { children?: any }) {
  const depth = useContext(Depth);
  return <Depth.Provider value={depth + 1}><div data-depth={depth + 1}>depth {depth + 1}{props.children}</div></Depth.Provider>;
}
export default function P() {
  return <Level><Level><Level /></Level></Level>;
}`,
	})
	for _, want := range []string{`data-depth="1"`, `data-depth="2"`, `data-depth="3"`} {
		if !strings.Contains(html, want) {
			t.Errorf("missing %q:\n%s", want, html)
		}
	}
	if strings.Contains(html, `data-depth="4"`) {
		t.Errorf("the innermost level reads its own provider:\n%s", html)
	}
}
