package build

import (
	"strings"
	"testing"
)

// `<Inner {...props} />` in a component used as another component's child
// forwards that component's own children, like passing the props one by one.
func TestSpreadPropsUnderWrapperChildren(t *testing.T) {
	t.Parallel()
	html, js := buildPageJS(t, map[string]string{
		"src/lib/pick.tsx": `import { onMount } from '@krate/runtime';
function Mount() { onMount(function () { document.body.dataset.up = "1"; }); return null; }
type Props = { name?: string; options?: string[]; children?: any };
function Control(props: Props) {
  return <div class="pick"><select name={props.name}>{(props.options || []).map((o) => <option>{o}</option>)}{props.children}</select><Mount /></div>;
}
export function Pick(props: Props) { return <Control {...props} />; }
`,
		"src/pages/index.tsx": `import { Pick } from '../lib/pick';
function Field(props: { label: string; children?: any }) { return <label><span>{props.label}</span>{props.children}</label>; }
export default function P() {
  return <main>
    <Field label="Plan"><Pick name="plan" options={["a", "b"]} /></Field>
    <Field label="Size"><Pick name="size"><optgroup label="G"><option>c</option></optgroup></Pick></Field>
  </main>;
}`,
	})
	for _, want := range []string{
		`<select name=plan><option>a</option><option>b</option></select>`,
		`<select name=size><optgroup label=G><option>c</option></optgroup></select>`,
	} {
		if !strings.Contains(strings.ReplaceAll(html, `"`, ""), want) {
			t.Errorf("missing %s:\n%s", want, html)
		}
	}
	if !strings.Contains(js, "onMount(") || strings.Count(js, "component ") != 2 {
		t.Errorf("each instance's hook must hydrate:\n%s", js)
	}
}

// `<a {...rest} />` renders the call-site children when they hold components,
// as it already did for plain elements and text.
func TestRestSpreadOnElementForwardsComponentChildren(t *testing.T) {
	t.Parallel()
	html, _ := buildPageJS(t, map[string]string{
		"src/components/tag.tsx": `export default function Tag({ label }: { label: string }) { return <span class="tag">{label}</span>; }`,
		"src/components/ext.tsx": `export default function Ext({ href, ...rest }: any) {
  if (href && href.startsWith('/')) return <a class="int" href={href} {...rest} />;
  return <a class="ext" href={href} target="_blank" {...rest} />;
}`,
		"src/pages/index.tsx": `import Ext from '../components/ext';
import Tag from '../components/tag';
export default function P() {
  return <main><Ext href="/a"><Tag label="One" /></Ext><Ext href="https://example.com/"><Tag label="Two" /> and text</Ext></main>;
}`,
	})
	html = strings.ReplaceAll(html, `"`, "")
	for _, want := range []string{
		`<a class=int href=/a><span class=tag>One</span></a>`,
		`<a class=ext href=https://example.com/ target=_blank><span class=tag>Two</span> and text</a>`,
	} {
		if !strings.Contains(html, want) {
			t.Errorf("missing %s:\n%s", want, html)
		}
	}
}
