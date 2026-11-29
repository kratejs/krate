import { createContext } from '@krate/runtime';

/**
 * What AnimatePresence, MotionConfig, LayoutGroup and LazyMotion give the
 * motion elements of other components under them: `{ s: scope, n }`. The
 * compiler reads it at the top of every component that renders motion
 * elements.
 */
export const MotionScope = createContext<unknown>(null);
