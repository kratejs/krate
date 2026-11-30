package build

import (
	"os"
	"path/filepath"
	"regexp"
	"strings"
	"testing"

	"github.com/kratejs/krate/packages/compiler/internal/config"
)

// motionProject writes a project with the repo's @krate/runtime and
// @krate/motion linked into node_modules and the given pages.
func motionProject(t *testing.T, pages map[string]string) (string, *config.Config) {
	t.Helper()
	repo, err := repoRootPath()
	if err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(filepath.Join(repo, "packages", "runtime", "dist", "index.js")); err != nil {
		requireE2E(t, "the runtime package is not built: %v", err)
	}
	root := t.TempDir()
	mods := filepath.Join(root, "node_modules", "@krate")
	if err := linkRuntimePackage(t, mods); err != nil {
		t.Skipf("cannot link the runtime package: %v", err)
	}
	if err := os.Symlink(filepath.Join(repo, "packages", "motion"), filepath.Join(mods, "motion")); err != nil {
		t.Skipf("cannot link @krate/motion: %v", err)
	}
	writeProjectFile(t, root, "package.json", `{"name":"motion-test","private":true,"type":"module"}`)
	for name, src := range pages {
		writeProjectFile(t, root, filepath.Join("src", "pages", name), src)
	}
	cfg := config.Default()
	cfg.PagesDir = filepath.Join(root, "src", "pages")
	cfg.OutDir = filepath.Join(root, "dist")
	if out, err := captureBuild(New(root, cfg)); err != nil {
		t.Fatalf("BuildAll: %v\n%s", err, out)
	}
	return root, cfg
}

// The static HTML of motion elements is their initial state, as
// motion/react renders it on the server: initial values (or the animate
// values under initial={false}), inherited variant labels, transforms in
// Motion's order, SVG attributes, and no Motion props as attributes.
func TestMotionStaticHTML(t *testing.T) {
	t.Parallel()
	_, cfg := motionProject(t, map[string]string{"index.tsx": `import { createSignal } from "@krate/runtime";
import { motion, AnimatePresence } from "@krate/motion";
const list = { hidden: { opacity: 0 }, show: { opacity: 1, transition: { staggerChildren: 0.1 } } };
const item = { hidden: { opacity: 0, y: 10 }, show: { opacity: 1, y: 0 } };
export default function Page() {
  const [open, setOpen] = createSignal(false);
  return (
    <main>
      <motion.div id="fade" data-test="x" aria-label="box" initial={{ opacity: 0, x: 20, scale: 0.5, rotate: 10 }} animate={{ opacity: 1, x: 0 }} whileHover={{ scale: 1.1 }} onClick={() => setOpen(!open())} style={{ color: "red" }}>fade</motion.div>
      <motion.div id="noinit" initial={false} animate={{ opacity: open() ? 1 : 0.5, x: [0, 50, 100] }}>noinit</motion.div>
      <motion.ul id="list" variants={list} initial="hidden" animate="show">
        {[1, 2].map((i) => <motion.li key={i} variants={item}>{i}</motion.li>)}
      </motion.ul>
      <AnimatePresence initial={false}>
        <motion.p id="presence" initial={{ opacity: 0 }} animate={{ opacity: 1 }}>p</motion.p>
      </AnimatePresence>
      <svg><motion.path id="path" d="M0 0L10 10" initial={{ pathLength: 0, fill: "#f00" }} animate={{ pathLength: 1 }} /></svg>
    </main>
  );
}`})
	html := visibleHTML(readOutput(t, cfg, "index.html"))
	for _, want := range []string{
		`<div id=fade data-test=x aria-label=box style="color:red;opacity:0;transform:translateX(20px) scale(0.5) rotate(10deg)">fade</div>`,
		`<div id=noinit style=opacity:0.5;transform:translateX(100px)>noinit</div>`,
		`<ul id=list style=opacity:0><li style=opacity:0;transform:translateY(10px)>1</li>`,
		`<p id=presence style=opacity:1>p</p>`,
		`id=path`,
		`fill=#f00`,
		`pathLength=1`,
		`stroke-dasharray="0px 1px"`,
	} {
		if !strings.Contains(html, want) {
			t.Errorf("missing %q in:\n%s", want, html)
		}
	}
	for _, not := range []string{"initial=", "animate=", "whilehover", "variants=", "[object Object]"} {
		if strings.Contains(strings.ToLower(html), not) {
			t.Errorf("motion prop %q rendered as an attribute:\n%s", not, html)
		}
	}
}

// Every page that animates loads one shared engine chunk instead of a copy
// of the engine in its own script, and only a page with a draggable or
// layout element loads the drag and layout code.
func TestMotionSharedEngineChunk(t *testing.T) {
	t.Parallel()
	_, cfg := motionProject(t, map[string]string{
		"index.tsx": `import { motion } from "@krate/motion";
export default function Page() {
  return <main><motion.div id="fade" initial={{ opacity: 0 }} animate={{ opacity: 1 }}>fade</motion.div></main>;
}`,
		"second.tsx": `import { motion } from "@krate/motion";
export default function Page() {
  return <main><motion.div id="slide" initial={{ x: 20 }} animate={{ x: 0 }} whileHover={{ scale: 1.1 }}>slide</motion.div></main>;
}`,
		"drag.tsx": `import { motion } from "@krate/motion";
export default function Page() {
  return <main><motion.div id="drag" drag layout>drag</motion.div></main>;
}`,
	})
	scriptRe := regexp.MustCompile(`<script src="?(/[^" >]+\.js)`)
	scripts := func(page string) []string {
		var out []string
		for _, m := range scriptRe.FindAllStringSubmatch(readOutput(t, cfg, page), -1) {
			out = append(out, m[1])
		}
		return out
	}
	engineOf := func(page string, list []string) string {
		var engine string
		for _, s := range list {
			if strings.HasPrefix(s, "/chunks/c/vendor-krate-motion-engine.") {
				if engine != "" {
					t.Errorf("%s loads two engine chunks: %v", page, list)
				}
				engine = s
			}
		}
		if engine == "" {
			t.Fatalf("%s loads no shared engine chunk: %v", page, list)
		}
		return engine
	}
	pages := map[string][]string{}
	for _, p := range []string{"index.html", "second/index.html", "drag/index.html"} {
		pages[p] = scripts(p)
	}
	engine := engineOf("index.html", pages["index.html"])
	for p, list := range pages {
		if got := engineOf(p, list); got != engine {
			t.Errorf("%s loads engine %s, index.html loads %s", p, got, engine)
		}
	}

	engineJS := readOutput(t, cfg, strings.TrimPrefix(engine, "/"))
	if !strings.Contains(engineJS, `__krateV`) || !strings.Contains(engineJS, `"@krate/motion/engine"`) {
		t.Errorf("the engine chunk does not register the engine:\n%.300s", engineJS)
	}
	for p, list := range pages {
		page := list[len(list)-1]
		if strings.HasPrefix(page, "/chunks/") {
			t.Fatalf("%s has no page script: %v", p, list)
		}
		js := readOutput(t, cfg, strings.TrimPrefix(page, "/"))
		if strings.Contains(js, "__krateVendor") || len(js) > 4000 {
			t.Errorf("%s inlines vendor code (%d bytes):\n%.400s", page, len(js), js)
		}
		if !strings.Contains(js, `__krateV["@krate/motion/engine"]`) {
			t.Errorf("%s does not read the engine from its chunk:\n%.400s", page, js)
		}
	}

	has := func(list []string, prefix string) bool {
		for _, s := range list {
			if strings.HasPrefix(s, prefix) {
				return true
			}
		}
		return false
	}
	for _, lazy := range []string{"/chunks/c/vendor-krate-motion-engine-drag.", "/chunks/c/vendor-krate-motion-engine-layout."} {
		if has(pages["index.html"], lazy) || has(pages["second/index.html"], lazy) {
			t.Errorf("a page without drag or layout loads %s*: %v %v", lazy, pages["index.html"], pages["second/index.html"])
		}
		if !has(pages["drag/index.html"], lazy) {
			t.Errorf("the drag page does not load %s*: %v", lazy, pages["drag/index.html"])
		}
	}
	if !has(pages["second/index.html"], "/chunks/c/vendor-krate-motion-engine-gestures.") || has(pages["index.html"], "/chunks/c/vendor-krate-motion-engine-gestures.") {
		t.Errorf("only the hover page should load the gestures chunk: %v %v", pages["index.html"], pages["second/index.html"])
	}
}
