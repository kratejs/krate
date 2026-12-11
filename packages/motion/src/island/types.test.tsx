/** @jsxImportSource preact */
// Type-checked only (tsc): motion/react code of a "use client" component,
// written against the island build under Preact's JSX.

import { useRef, useState } from 'preact/hooks';
import { AnimatePresence, motion, useInView, useMotionValueEvent, useScroll, useTransform, type Variants } from './index.js';

const item: Variants = { hidden: { y: 10, opacity: 0 }, show: { y: 0, opacity: 1 } };

export function Panel(props: { items: string[] }) {
  const ref = useRef<HTMLDivElement>(null);
  const [open, setOpen] = useState(false);
  const inView = useInView(ref, { once: true });
  const { scrollYProgress } = useScroll({ target: ref, offset: ['start end', 'end start'] });
  const y = useTransform(scrollYProgress, [0, 1], ['0%', '50%']);
  useMotionValueEvent(scrollYProgress, 'change', (v) => v > 0.5);
  return (
    <div ref={ref}>
      <motion.button whileHover={{ scale: 1.1 }} onClick={() => setOpen(!open)} style={{ y }}>
        {inView ? 'seen' : 'not yet'}
      </motion.button>
      <AnimatePresence mode="wait">
        {open && (
          <motion.ul key="list" initial="hidden" animate="show" exit="hidden" transition={{ staggerChildren: 0.05 }}>
            {props.items.map((i) => (
              <motion.li key={i} variants={item}>
                {i}
              </motion.li>
            ))}
          </motion.ul>
        )}
      </AnimatePresence>
    </div>
  );
}
