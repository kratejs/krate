package motionjsx

import (
	"strings"
	"testing"

	"github.com/kratejs/krate/packages/compiler/internal/astprint"
	"github.com/kratejs/krate/packages/compiler/internal/lexer"
	"github.com/kratejs/krate/packages/compiler/internal/parser"
)

func rewrite(t *testing.T, src string) (string, bool) {
	t.Helper()
	p := parser.New(lexer.ForFile("page.tsx", src).Tokenize())
	p.Filename = "page.tsx"
	p.SetSource(src)
	prog := p.ParseProgram()
	if errs := p.Errors(); len(errs) > 0 {
		t.Fatalf("parse: %v", errs)
	}
	changed := Rewrite(prog)
	return astprint.Print(prog), changed
}

func mustContain(t *testing.T, out string, wants ...string) {
	t.Helper()
	for _, w := range wants {
		if !strings.Contains(out, w) {
			t.Errorf("missing %q in:\n%s", w, out)
		}
	}
}

func mustNotContain(t *testing.T, out string, nots ...string) {
	t.Helper()
	for _, w := range nots {
		if strings.Contains(out, w) {
			t.Errorf("unexpected %q in:\n%s", w, out)
		}
	}
}

// A motion element becomes the plain element: attributes stay, motion props
// move into the ref's props getter, and the style is the build-time initial
// state.
func TestRewriteMotionElement(t *testing.T) {
	out, changed := rewrite(t, `import { motion } from "@krate/motion";
export default function Page() {
  const [open, setOpen] = createSignal(false);
  return <motion.div id="box" class={open() ? "a" : "b"} onClick={() => setOpen(!open())} initial={{ opacity: 0 }} animate={{ x: open() ? 100 : 0 }} whileHover={{ scale: 1.1 }} style={{ color: "red" }}>hi</motion.div>;
}`)
	if !changed {
		t.Fatal("expected a rewrite")
	}
	mustContain(t, out,
		`<div id="box"`,
		`onClick=`,
		`ref={__kmRef(() => ({ initial: { opacity: 0 }, animate: { x: open() ? 100 : 0 }, whileHover: { scale: 1.1 }, style: { color: "red" } })`,
		`"div", [__kmGestures], true)}`,
		`import { gestureFeatures as __kmGestures } from "@krate/motion/engine/gestures"`,
		`style={untrack(() => __kmStyle({ color: "red" }, __kmTarget({ opacity: 0 }, { x: open() ? 100 : 0 }, undefined, undefined, undefined, undefined, undefined, undefined), false))}`,
		`</div>`,
		`import { __kmRef } from "@krate/motion/engine"`,
		`import { untrack } from "@krate/runtime"`,
		`function __kmStyle(`,
		`const __kmCtx = __KmScope.useContext()`,
		`import { MotionScope as __KmScope } from "@krate/motion"`,
	)
	mustNotContain(t, out, "motion.div", `import { motion }`)
}

// Variant labels pass from a motion element to the motion elements written
// inside it, and AnimatePresence gets a scope created at the top of the
// component that its children use.
func TestRewriteInheritanceAndPresence(t *testing.T) {
	out, _ := rewrite(t, `import { motion, AnimatePresence } from "@krate/motion";
const v = { hidden: { opacity: 0 }, show: { opacity: 1 } };
export default function Page(props) {
  return <AnimatePresence initial={false} mode="wait">
    <motion.ul initial="hidden" animate="show" variants={v}>
      {props.items.map((i) => <motion.li key={i} variants={v} exit={{ opacity: 0 }}>{i}</motion.li>)}
    </motion.ul>
  </AnimatePresence>;
}`)
	mustContain(t, out,
		`const __kmS1 = __kmScope("presence", () => ({ initial: false, mode: "wait" }), __kmCtx)`,
		`<AnimatePresence initial={false} mode="wait" __kmScope={__kmS1}>`,
		`__kmTarget(undefined, undefined, v, undefined, "hidden", "show", false, undefined)`,
		`<li key={i}`,
		`__kmS1, "li"`,
		`import { __kmRef, __kmScope } from "@krate/motion/engine"`,
	)
}

// Drag and layout props load their features; m elements skip the strict check.
func TestRewriteFeaturesAndSVG(t *testing.T) {
	out, _ := rewrite(t, `import { m } from "@krate/motion";
export function Card() {
  let el;
  return <svg><m.circle ref={el} cx={10} initial={{ pathLength: 0 }} animate={{ pathLength: 1 }} /><m.div drag="x" layout dragConstraints={{ left: 0, right: 100 }} /></svg>;
}`)
	mustContain(t, out,
		`"circle")`,
		`(__kmEl) => {`,
		`el = __kmEl`,
		`{...untrack(() => __kmAttrs(__kmTarget(`,
		`[__kmLayout, __kmDrag])`,
		`import { dragFeatures as __kmDrag } from "@krate/motion/engine/drag"`,
		`import { layoutFeatures as __kmLayout } from "@krate/motion/engine/layout"`,
	)
	mustNotContain(t, out, "true)}")
}

// motion.create(Component) in the module renders the component with the ref
// and style; the declaration goes once nothing reads it.
func TestRewriteCreate(t *testing.T) {
	out, _ := rewrite(t, `import { motion } from "@krate/motion";
import { Button } from "./button";
const MotionButton = motion.create(Button);
export default function Page() {
  return <MotionButton label="go" whileTap={{ scale: 0.9 }} />;
}`)
	mustContain(t, out, `<Button label="go" ref={__kmRef(() => ({ whileTap: { scale: 0.9 } })`, `"Button", [__kmGestures])`)
	mustNotContain(t, out, "motion.create", "MotionButton")
}

// A spread keeps its DOM attributes on the element (motion props filtered
// out) and passes the whole object to the motion props getter.
func TestRewriteSpread(t *testing.T) {
	out, _ := rewrite(t, `import { motion } from "@krate/motion";
export function Box(props) {
  return <motion.section {...props} />;
}`)
	mustContain(t, out, `{...__kmDom(props)}`, `__kmRef(() => ({ ...props })`)
}

func TestRewriteSkipsOtherModules(t *testing.T) {
	if _, changed := rewrite(t, `import { motion } from "framer-motion";
export default function P() { return <motion.div animate={{ x: 1 }} />; }`); changed {
		t.Fatal("only @krate/motion imports are compiled")
	}
	if !Mentions(`import x from "@krate/motion"`) || Mentions(`import x from "motion"`) {
		t.Fatal("Mentions")
	}
}

func TestIsMotionProp(t *testing.T) {
	for _, p := range []string{"initial", "animate", "whileHover", "drag", "dragConstraints", "layoutId", "onTap", "onPanStart", "onLayoutAnimationComplete", "onHoverStart", "viewport", "transition"} {
		if !IsMotionProp(p) {
			t.Errorf("%s should be a motion prop", p)
		}
	}
	for _, p := range []string{"draggable", "onClick", "id", "class", "onDragOver", "style"} {
		if IsMotionProp(p) {
			t.Errorf("%s should be an attribute", p)
		}
	}
}

// An async component is a server component: its motion elements and
// providers read no context and hoist nothing, so the component body stays
// as written and the element renders its initial state.
func TestRewriteAsyncServerComponent(t *testing.T) {
	out, changed := rewrite(t, `import { motion, AnimatePresence } from "@krate/motion";
export default async function Page() {
  const data = await load();
  return <AnimatePresence initial={false}><motion.div initial={{ opacity: 0 }} animate={{ opacity: 1 }}>{data.title}</motion.div></AnimatePresence>;
}
export const Card = async () => <motion.p initial={{ y: 10 }} animate={{ y: 0 }} />;`)
	if !changed {
		t.Fatal("expected a rewrite")
	}
	mustContain(t, out,
		`<div ref={__kmRef(`,
		`__kmTarget({ opacity: 0 }, { opacity: 1 }`,
		`<p ref={__kmRef(`,
	)
	mustNotContain(t, out, "__kmCtx", "__KmScope", "__kmS1", "motion.div", "motion.p")
}
