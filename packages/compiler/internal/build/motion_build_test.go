package build

import (
	"os"
	"path/filepath"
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
