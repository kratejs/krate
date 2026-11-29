package build

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
)

// react-dom in server code: createPortal renders nothing (a portal is not
// part of the server HTML) and the APIs React 19 removed import fine, both in
// a page server bundle and in the generateStaticParams bootstrap; only a call
// fails, with KR8001.
func TestReactDOMExportsInServerBundles(t *testing.T) {
	t.Parallel()
	_, cfg := externalsProjectPrep(t, map[string]string{
		"node_modules/fake-legacy/package.json": `{"name":"fake-legacy","version":"1.0.0","type":"module","main":"index.js","peerDependencies":{"react":"*","react-dom":"*"}}`,
		"node_modules/fake-legacy/index.js": `import { findDOMNode } from "react-dom";
export const slugs = ["a"];
export function legacyNode(x) { return findDOMNode(x); }`,
		"src/lib/portal.ts": `import { createPortal, findDOMNode } from "react-dom";
export function portalInfo() {
  let removed = "";
  try { findDOMNode(null); } catch (e) { removed = String((e as Error).message).slice(0, 8); }
  return String(createPortal("x", null)) + "|" + removed;
}`,
		"src/pages/[slug].tsx": `import { slugs } from "fake-legacy";
import { portalInfo } from "../lib/portal";
export async function generateStaticParams() { return slugs.map((slug) => ({ slug })); }
export default async function Row({ params }: any) { return <p id="info">{params.slug}:{portalInfo()}</p>; }`,
	}, "", nil, func(root string) { withPreact(t, root) })
	data, err := os.ReadFile(filepath.Join(cfg.OutDir, "a", "index.html"))
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(string(data), "a:null|[KR8001]") {
		t.Errorf("unexpected render:\n%s", data)
	}
}
