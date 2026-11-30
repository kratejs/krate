"use client";
// A motion/react component, as `krate migrate nextjs` leaves it with the
// import pointed at @krate/motion. The same module is compiled into a Krate
// page (pages/index.tsx) and runs as a Preact island on a server-rendered
// page (pages/island.tsx).
import { useRef, useState } from "react";
import { AnimatePresence, motion, useScroll, useTransform, type Variants } from "@krate/motion";

const list: Variants = {
  hidden: { opacity: 0 },
  show: { opacity: 1, transition: { staggerChildren: 0.15, duration: 0.1 } },
};
const item: Variants = {
  hidden: { opacity: 0, x: -30 },
  show: { opacity: 1, x: 0, transition: { duration: 0.2 } },
};

function log(entry: string) {
  const w = window as unknown as { __log?: string[] };
  (w.__log ??= []).push(entry);
}

export default function Showcase() {
  const [moved, setMoved] = useState(false);
  const [shown, setShown] = useState(true);
  const [rows, setRows] = useState(["a", "b", "c"]);
  const [wide, setWide] = useState(false);
  const [tab, setTab] = useState("one");
  const area = useRef<HTMLDivElement>(null);
  const { scrollYProgress } = useScroll();
  const progress = useTransform(scrollYProgress, [0, 1], [0, 1]);
  return (
    <div style={{ paddingBottom: "1600px" }}>
      <motion.div id="progress" style={{ position: "fixed", top: 0, left: 0, width: "100%", height: "4px", background: "red", scaleX: progress, originX: 0 }} />
      <motion.h2 id="fade" initial={{ opacity: 0, y: 40 }} animate={{ opacity: 1, y: 0 }} transition={{ duration: 0.3 }}>
        fade
      </motion.h2>
      <button id="move" onClick={() => setMoved(!moved)}>move</button>
      <motion.div id="slide" animate={{ x: moved ? 120 : 0 }} transition={{ duration: 0.2 }} onAnimationComplete={() => log("slide")}>
        slide
      </motion.div>
      <motion.button id="press" whileHover={{ scale: 1.2 }} whileTap={{ scale: 0.8 }} transition={{ duration: 0.05 }}>
        press
      </motion.button>
      <motion.ul id="list" variants={list} initial="hidden" animate="show">
        {[1, 2, 3].map((i) => (
          <motion.li key={i} className="stagger" variants={item}>
            item {i}
          </motion.li>
        ))}
      </motion.ul>
      <button id="toggle" onClick={() => setShown(!shown)}>toggle</button>
      <AnimatePresence onExitComplete={() => log("exited")}>
        {shown && (
          <motion.p key="note" id="note" initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={{ duration: 0.4 }}>
            note
          </motion.p>
        )}
      </AnimatePresence>
      <button id="drop" onClick={() => setRows(rows.slice(1))}>drop</button>
      <ul>
        <AnimatePresence>
          {rows.map((r) => (
            <motion.li key={r} id={"row-" + r} initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={{ duration: 0.4 }}>
              row {r}
            </motion.li>
          ))}
        </AnimatePresence>
      </ul>
      <div id="area" ref={area} style={{ position: "relative", width: "300px", height: "120px", background: "#eee" }}>
        <motion.div id="knob" drag dragConstraints={area} dragElastic={0} dragMomentum={false} style={{ width: "40px", height: "40px", background: "navy" }} />
      </div>
      <button id="grow" onClick={() => setWide(!wide)}>grow</button>
      <motion.div id="bar" layout transition={{ duration: 0.4 }} style={{ height: "20px", background: "green", width: wide ? "300px" : "100px" }} />
      <div style={{ display: "flex", gap: "120px" }}>
        {["one", "two"].map((t) => (
          <button key={t} id={"tab-" + t} onClick={() => setTab(t)} style={{ width: "80px" }}>
            {t}
            {tab === t && <motion.div id="underline" layoutId="underline" transition={{ duration: 0.4 }} style={{ height: "3px", background: "black" }} />}
          </button>
        ))}
      </div>
    </div>
  );
}
