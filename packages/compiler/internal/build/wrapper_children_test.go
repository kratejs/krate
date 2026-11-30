package build

import (
	"strings"
	"testing"
)

// A component that passes its `{props.children}` into the children of another
// component nested in a third renders them there.
func TestWrapperChildrenThroughNestedComponents(t *testing.T) {
	pages, err := componentsProject(t, map[string]string{
		"src/components/wrap.tsx": `import { Dialog } from '@krate/components';
import { onMount } from '@krate/runtime';
function Mount() { onMount(function () { document.body.dataset.up = "1"; }); return null; }
function Box(props: { children?: any }) { return <div class="box">{props.children}</div>; }
export function Nested(props: { children?: any }) {
  return <Box><Box>{props.children}</Box></Box>;
}
export function Modal(props: { title: string; children?: any }) {
  return <Dialog><Dialog.Trigger>Open</Dialog.Trigger><Dialog.Content><Dialog.Title>{props.title}</Dialog.Title>{props.children}<Mount /></Dialog.Content></Dialog>;
}
`,
		"src/pages/index.tsx": `import { Nested, Modal } from '../components/wrap';
export default function P() {
  return <main><Nested><p>nested body</p></Nested><Modal title="T"><p>dialog body</p></Modal></main>;
}
`,
	}, "")
	if err != nil {
		t.Fatalf("build: %v", err)
	}
	html := pages[""]
	if !strings.Contains(html, `<div class=box><div class=box><p>nested body</p></div></div>`) {
		t.Errorf("children of a doubly nested wrapper are missing:\n%s", html)
	}
	if !strings.Contains(html, "<p>dialog body</p>") {
		t.Errorf("children passed into a dialog's content are missing:\n%s", html)
	}
	if strings.Contains(html, "__children__") {
		t.Errorf("a children placeholder is left in the page:\n%s", html)
	}
}
