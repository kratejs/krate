package build

import (
	"strings"
	"testing"
)

// A component given component children stays static when nothing it renders
// hydrates: a class computed by a module helper from the whole props object,
// a tag held in a local, and locals in a wrapper whose children are such
// components fold at build time and ship no script.
func TestComponentChildrenWithLocalsStayStatic(t *testing.T) {
	t.Parallel()
	html, js := buildPageJS(t, map[string]string{
		"src/pages/index.tsx": `function LockIcon() { return <svg viewBox="0 0 24 24"><path d="M5 5h14v14H5z" /></svg>; }
function buttonClass(p: any) { return "btn" + (p.class ? " " + p.class : "") + (p.size ? " btn--" + p.size : ""); }
function B(props: { href?: string; children?: any; class?: string; size?: string }) {
  return <a class={buttonClass(props)} href={props.href}>{props.children}</a>;
}
function Card(props: { as?: string; children?: any }) {
  var Tag = props.as || "div";
  return <Tag class="card">{props.children}</Tag>;
}
function Hero(props: { id?: string; children?: any }) {
  var baseId = props.id || "hero";
  var plans = [1, 2].map((n) => "p" + n);
  return <section aria-labelledby={baseId + "-title"}><h2 id={baseId + "-title"}>{plans.join(",")}</h2>{props.children}</section>;
}
export default function P() {
  return <main>
    <B href="/x" size="lg"><LockIcon /> Go</B>
    <Card as="article"><LockIcon /></Card>
    <Hero><B href="/y"><LockIcon /> Y</B></Hero>
  </main>;
}`,
	})
	if js != "" || strings.Contains(html, "<script") {
		t.Fatalf("page must ship no script:\nHTML:\n%s\nJS:\n%s", html, js)
	}
	for _, want := range []string{`<a class="btn btn--lg" href="/x"><svg`, `<article class="card"><svg`, `<h2 id="hero-title">p1,p2</h2><a class="btn" href="/y">`} {
		if !strings.Contains(html, want) {
			t.Errorf("missing %s:\n%s", want, html)
		}
	}
}
