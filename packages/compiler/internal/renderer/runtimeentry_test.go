package renderer

import (
	"testing"

	"github.com/kratejs/krate/packages/compiler/internal/annotator"
	"github.com/kratejs/krate/packages/compiler/internal/bundler"
	"github.com/kratejs/krate/packages/compiler/internal/config"
	"github.com/kratejs/krate/packages/compiler/internal/irtree"
)

// emitHydration builds src and returns its hydration script.
func emitHydration(t *testing.T, src string, static bool, scope string) string {
	t.Helper()
	prog := parseProg(t, src)
	bundler.RewriteReact(prog)
	ann := annotator.Annotate(prog, &config.Config{}, "page.tsx", src)
	tree := irtree.Build(prog, ann)
	result := NewEmitter().Emit(tree)
	EmitMeta(tree, result)
	result.StaticRuntime = static
	if scope != "" {
		for i := range result.Signatures {
			result.Signatures[i].RouteScope = scope
		}
	}
	return GenerateNewHydrationJS(result)
}

const entrySrc = `import { createSignal, createEffect } from "@krate/runtime";
function Note(props) {
  createEffect(() => console.log(props.text));
  return <p>note</p>;
}
export default function App() {
  const [open, setOpen] = createSignal(false);
  return <main><button onClick={() => setOpen(!open())}>toggle</button><Note text="hi" /></main>;
}`

const remountSrc = `import { createSignal, createEffect } from "@krate/runtime";
function Note(props) {
  createEffect(() => console.log(props.text));
  return <p>note</p>;
}
export default function App() {
  const [open, setOpen] = createSignal(false);
  return <main><button onClick={() => setOpen(!open())}>toggle</button>{open() && <Note text="hi" />}</main>;
}`

var probes = []string{"typeof krate", "typeof reinitRouter", "typeof initRouter", "window.krateMountPortals"}

func TestStaticRuntimeCallsEntryPointsDirectly(t *testing.T) {
	js := emitHydration(t, entrySrc, true, "")
	mustContain(t, "js", js,
		"refreshSlots();", "krateRefsHold();", "var __ko=krateOwner;\n", "__ko(null);",
		"krateMountPortals();", "krateRefsFlush();",
		"krateMountFields(document.getElementById('root')||document.body);", "reinitRouter();")
	// Nothing remounts, so krateMount is not even declared.
	mustNotContain(t, "js", js, append(probes, "__km", "krateMount;")...)

	js = emitHydration(t, remountSrc, true, "")
	mustContain(t, "js", js, "var __km=krateMount;\n", "__km(")
	mustNotContain(t, "js", js, probes...)
}

func TestProbingRuntimeKeepsProbes(t *testing.T) {
	for _, src := range []string{entrySrc, remountSrc} {
		js := emitHydration(t, src, false, "")
		mustContain(t, "js", js,
			"if(typeof krateRefsHold==='function')krateRefsHold();",
			"var __ko=typeof krateOwner==='function'?krateOwner:function(){};",
			"var __km=typeof krateMount==='function'?krateMount:function(i,p,c,s,f){f();};",
			"if(window.krateMountPortals)window.krateMountPortals();",
			"if(typeof krateRefsFlush==='function')krateRefsFlush();",
			"if(typeof krateMountFields==='function')krateMountFields(",
			"if(typeof reinitRouter==='function'){reinitRouter();}else if(typeof initRouter==='function'){initRouter();}")
	}
}

func TestLazyChunkPrelude(t *testing.T) {
	static := lazyChunkPrelude(true, "__ko(null);")
	mustContain(t, "static", static, "var __ko=krateOwner;\n")
	mustNotContain(t, "static", static, "__km", "typeof krate")
	mustContain(t, "static", lazyChunkPrelude(true, `__km("a",null,[],null,function(){});`), "var __km=krateMount;\n")
	mustContain(t, "probing", lazyChunkPrelude(false, ""),
		"var __ko=typeof krateOwner==='function'?krateOwner:function(){};",
		"var __km=typeof krateMount==='function'?krateMount:function(i,p,c,s,f){f();};")
}

func TestStaticRuntimeRouteScope(t *testing.T) {
	js := emitHydration(t, entrySrc, true, "layout")
	mustContain(t, "js", js, "if(krateEnterScope(\"layout\")){\n", "\nkrateLeaveScope();}\n")
	mustNotContain(t, "js", js, "typeof krate")

	js = emitHydration(t, entrySrc, false, "layout")
	mustContain(t, "js", js,
		"if(typeof krateEnterScope!=='function'||krateEnterScope(\"layout\")){\n",
		"if(typeof krateEnterScope==='function')krateLeaveScope();}\n")
}
