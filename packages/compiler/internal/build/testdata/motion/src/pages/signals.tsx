// Krate-native code: signals drive motion props, and the bridges between
// signals and motion values.
import { createSignal } from "@krate/runtime";
import { AnimatePresence, motion, motionValueSignal, signalMotionValue, useMotionValue } from "@krate/motion";

export default function Signals() {
  const [count, setCount] = createSignal(0);
  const [items, setItems] = createSignal([1, 2, 3]);
  const x = useMotionValue(0);
  const shown = motionValueSignal(x);
  const width = signalMotionValue(() => 50 + count() * 10);
  return (
    <main>
      <button id="inc" onClick={() => setCount(count() + 1)}>inc</button>
      <motion.div id="box" initial={false} animate={{ x: count() * 50, opacity: count() % 2 ? 0.5 : 1 }} transition={{ duration: 0.2 }}>
        box
      </motion.div>
      <motion.div id="wide" style={{ width, height: "10px", background: "blue" }} />
      <button id="nudge" onClick={() => x.set(x.get() + 10)}>nudge</button>
      <p id="x">{String(shown())}</p>
      <button id="remove" onClick={() => setItems(items().slice(0, -1))}>remove</button>
      <ul>
        <AnimatePresence>
          {items().map((i) => (
            <motion.li key={i} id={"item-" + i} exit={{ opacity: 0, transition: { duration: 0.3 } }}>
              {i}
            </motion.li>
          ))}
        </AnimatePresence>
      </ul>
    </main>
  );
}
