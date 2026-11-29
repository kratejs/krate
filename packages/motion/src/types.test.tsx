// Type-checked only (tsc): motion/react code written for Krate pages, with
// signals, variants, gestures, drag, layout, presence and the hooks.

import { createSignal } from '@krate/runtime';
import {
  AnimatePresence,
  LayoutGroup,
  motion,
  MotionConfig,
  Reorder,
  animate,
  stagger,
  useAnimate,
  useInView,
  useMotionValue,
  useScroll,
  useSpring,
  useTransform,
  useCycle,
  type Variants,
} from './index.js';

const list: Variants = {
  hidden: { opacity: 0 },
  show: (i: number) => ({ opacity: 1, transition: { delay: i * 0.1, staggerChildren: 0.05 } }),
};

export default function Page() {
  const [open, setOpen] = createSignal(false);
  const [items, setItems] = createSignal([1, 2, 3]);
  const x = useMotionValue(0);
  const opacity = useTransform(x, [0, 100], [1, 0]);
  const spring = useSpring(x, { stiffness: 300 });
  const { scrollYProgress } = useScroll();
  const [scope, run] = useAnimate();
  const [width, cycleWidth] = useCycle(100, 200);
  let box: HTMLDivElement | undefined;
  const inView = useInView({ current: null });
  return (
    <MotionConfig transition={{ duration: 0.2 }} reducedMotion="user">
      <motion.div
        ref={box}
        class={open() ? 'open' : 'closed'}
        initial={{ opacity: 0, x: -20 }}
        animate={{ opacity: 1, x: open() ? 100 : 0, backgroundColor: '#ff0000' }}
        exit={{ opacity: 0 }}
        transition={{ type: 'spring', stiffness: 200, damping: 20, x: { duration: 0.3 } }}
        whileHover={{ scale: 1.05 }}
        whileTap={{ scale: 0.95 }}
        whileInView={{ opacity: 1 }}
        viewport={{ once: true, amount: 0.5 }}
        onClick={() => setOpen(!open())}
        onAnimationComplete={() => run('li', { opacity: 1 }, { delay: stagger(0.1) })}
        style={{ x, opacity, scaleX: spring, originX: 0 }}
      />
      <motion.ul variants={list} initial="hidden" animate="show" custom={2}>
        <AnimatePresence mode="popLayout" initial={false} onExitComplete={() => {}}>
          {items().map((i) => (
            <motion.li key={i} layout variants={list} exit={{ opacity: 0 }} onTap={() => setItems(items().filter((n) => n !== i))}>
              {i}
            </motion.li>
          ))}
        </AnimatePresence>
      </motion.ul>
      <LayoutGroup id="tabs">{open() && <motion.span layoutId="underline" />}</LayoutGroup>
      <motion.div drag="x" dragConstraints={{ left: 0, right: 100 }} dragElastic={0.2} onDragEnd={(_e, info) => info.velocity.x} whileDrag={{ scale: 1.1 }} />
      <motion.svg viewBox="0 0 10 10">
        <motion.path d="M0 0L10 10" initial={{ pathLength: 0 }} animate={{ pathLength: 1 }} />
      </motion.svg>
      <motion.div ref={scope} style={{ width: width(), scaleX: scrollYProgress }} onHoverStart={() => cycleWidth()}>
        {inView() ? 'in' : 'out'}
      </motion.div>
      <Reorder.Group axis="y" values={items()} onReorder={setItems}>
        {items().map((i) => (
          <Reorder.Item key={i} value={i}>
            {i}
          </Reorder.Item>
        ))}
      </Reorder.Group>
      <button onClick={() => animate(x, 100, { type: 'spring' })}>go</button>
    </MotionConfig>
  );
}
