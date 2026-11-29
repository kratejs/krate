import { afterEach, describe, expect, it, vi } from 'vitest';
import { __krateAction, __krateActionState } from './actions.js';
import { createReactCompatExtras } from './react-compat';

const redirecting = () =>
  new Response(JSON.stringify({ ok: true, result: null, redirect: '/done' }), { headers: { 'content-type': 'application/json' } });

afterEach(() => {
  vi.unstubAllGlobals();
});

// Like Next's redirect(), a redirecting action produces no next state: the
// page is replaced, and the component never renders state === null.
describe('useActionState and a redirecting action', () => {
  it('keeps the state in the runtime useActionState', async () => {
    vi.stubGlobal('fetch', vi.fn(async () => redirecting()));
    vi.stubGlobal('navigate', vi.fn());
    const setState = vi.fn();
    const dispatch = __krateActionState(__krateAction('r1') as never, () => ({ error: '' }), setState, () => {});
    const run = (dispatch as unknown as { __krateRun: (p: unknown) => Promise<boolean> }).__krateRun;
    await run(new FormData());
    expect(setState).not.toHaveBeenCalled();
    expect((globalThis as { navigate?: ReturnType<typeof vi.fn> }).navigate).toHaveBeenCalledWith('/done');
  });

  it('keeps the state in the compat useActionState', async () => {
    vi.stubGlobal('fetch', vi.fn(async () => redirecting()));
    vi.stubGlobal('navigate', vi.fn());
    const sets: unknown[] = [];
    const refs: { current: unknown }[] = [];
    const ri = 0;
    const c: any = {
      useState: (v: unknown) => [v, (next: unknown) => sets.push(next)],
      useRef: () => (refs[ri] ??= { current: null }),
      useEffect: () => {}, useCallback: (f: unknown) => f,
      useContext: () => ({}), createContext: () => ({ Provider: () => null }), createElement: () => ({}),
    };
    const { useActionState } = createReactCompatExtras(c, {});
    const [, dispatch] = useActionState(__krateAction('r2'), { error: '' });
    await dispatch(new FormData());
    // Only pending flags were set, never a next state.
    expect(sets.filter((s) => typeof s === 'function')).toEqual([]);
  });
});
