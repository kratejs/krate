package build

import (
	"path/filepath"
	"strings"
	"testing"
)

// A package written for Next.js imports next/navigation itself. In a client
// component it resolves to the runtime's hooks, not to Next's, which throw
// "invariant expected app router to be mounted" without Next's App Router;
// the Next.js names the runtime lacks still import.
func TestNextNavigationInDependencies(t *testing.T) {
	t.Parallel()
	ensureRuntimeDist(t)
	b, root := scProject(t, map[string]string{
		"src/components/Finder.tsx": `"use client";
import { SearchShell } from "fake-search";
import { useState } from "react";
export default function Finder() {
  const [open] = useState(false);
  return <SearchShell open={open} />;
}`,
		"src/pages/docs.tsx": `import Finder from "../components/Finder";
export default function Docs() { return <main><Finder /></main>; }`,
		"node_modules/fake-search/package.json": `{"name":"fake-search","version":"1.0.0","type":"module","main":"index.js","peerDependencies":{"react":"*","next":"*"}}`,
		"node_modules/fake-search/index.js": `import React from "react";
import { usePathname, useRouter, useServerInsertedHTML, ReadonlyURLSearchParams } from "next/navigation.js";
export function SearchShell(props) {
  const pathname = usePathname();
  const router = useRouter();
  useServerInsertedHTML(() => null);
  return React.createElement("p", { id: "shell", "data-push": typeof router.push, "data-ro": typeof ReadonlyURLSearchParams }, "at " + pathname + (props.open ? " open" : ""));
}`,
		"node_modules/next/package.json":  `{"name":"next","version":"15.0.0","exports":{"./navigation":"./navigation.js","./navigation.js":"./navigation.js"}}`,
		"node_modules/next/navigation.js": `throw new Error("invariant expected app router to be mounted");`,
	})
	withPreact(t, root)
	if err := linkRuntimePackage(t, filepath.Join(root, "node_modules", "@krate")); err != nil {
		t.Fatal(err)
	}
	out, err := captureBuild(b)
	if err != nil {
		t.Fatalf("BuildAll failed: %v\n%s", err, out)
	}
	html := builtPageHTML(t, filepath.Join(root, "dist"), "docs")
	if !strings.Contains(html, `data-push=function`) || !strings.Contains(html, ">at /") || !strings.Contains(html, `data-ro=function`) {
		t.Errorf("the package did not render with the runtime's hooks:\n%s", html)
	}
}
