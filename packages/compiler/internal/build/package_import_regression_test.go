package build

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestLinkedCommonJSClientBinding(t *testing.T) {
	t.Parallel()
	root := t.TempDir()
	writeFileRel(t, root, "src/pages/index.tsx", `import pkg from "station";
 export default function Home(){return <main>{pkg.token}</main>}`)
	writeFileRel(t, root, "src/station/package.json", `{"name":"station","main":"index.cjs"}`)
	writeFileRel(t, root, "src/station/index.cjs", `module.exports={token:"linked-cjs-result"};`)
	if err := os.MkdirAll(filepath.Join(root, "node_modules"), 0755); err != nil {
		t.Fatal(err)
	}
	if err := os.Symlink(filepath.Join(root, "src", "station"), filepath.Join(root, "node_modules", "station")); err != nil {
		t.Skipf("symlinks unavailable: %v", err)
	}
	if log, err, _ := buildChunkProject(t, root, true); err != nil {
		t.Fatalf("%v\n%s", err, log)
	}
	if js := readPageJS(t, root, ""); !strings.Contains(js, "linked-cjs-result") {
		t.Fatalf("missing linked package binding in page script: %s", js)
	}
}

func TestImportChunkUsesBrowserPackageEntry(t *testing.T) {
	t.Parallel()
	root := t.TempDir()
	writeFileRel(t, root, "src/pages/index.tsx", `export default function Home(){
 return <button onClick={async()=>{const mod=await import("station"); console.log(mod.target)}}>Load</button>}`)
	writeFileRel(t, root, "node_modules/station/package.json", `{"name":"station","exports":{".":{"browser":"./client.mjs","node":"./server.js","default":"./fallback.js"}}}`)
	for _, file := range []string{"client.mjs", "server.js", "fallback.js"} {
		writeFileRel(t, root, "node_modules/station/"+file, `export const target="`+file+`";`)
	}
	// A bare import names a package even if a sibling file has the same name.
	writeFileRel(t, root, "src/pages/station.ts", `export const target="sibling";`)
	log, err, chunks := buildChunkProject(t, root, true)
	if err != nil {
		t.Fatalf("%v\n%s", err, log)
	}
	if js := readPageJS(t, root, ""); !strings.Contains(js, "/chunks/client-") {
		t.Fatalf("missing browser chunk URL: %s", js)
	}
	if !strings.Contains(chunks["client"], "client.mjs") {
		t.Fatalf("missing client module: %s", chunks["client"])
	}
}
