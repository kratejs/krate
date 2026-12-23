import { createSignal, createEffect, createRef, onMount, onCleanup, getNavigationState, subscribeNavigation } from '@krate/runtime';

// The browser globals compiled logic serves: the window's size and resize
// listeners, media queries, storage, the title and the attributes of
// <html> and <body>, document key listeners, scrolling, the clipboard's
// text, fetch, animation frames and the focused element.
export default function Platform() {
  const [size, setSize] = createSignal('');
  const [wide, setWide] = createSignal(false);
  const [count, setCount] = createSignal(0);
  const [keys, setKeys] = createSignal('');
  const [pasted, setPasted] = createSignal('');
  const [data, setData] = createSignal('');
  const [frames, setFrames] = createSignal(0);
  const [scrolled, setScrolled] = createSignal(0);
  const [focused, setFocused] = createSignal('no');
  const [nav, setNav] = createSignal('');
  const field = createRef();

  onMount(() => {
    const st = getNavigationState();
    setNav(st.pathname + ' ' + st.search + ' ' + st.hash + ' ' + st.status);
    onCleanup(subscribeNavigation((s) => setNav(s.pathname + ' ' + s.hash + ' ' + s.status)));
    const stored = localStorage.getItem('platform-count');
    if (stored !== null) setCount(Number(stored));
    setSize(window.innerWidth + 'x' + window.innerHeight);
    const onResize = () => setSize(window.innerWidth + 'x' + window.innerHeight);
    window.addEventListener('resize', onResize);
    const mq = window.matchMedia('(min-width: 800px)');
    setWide(mq.matches);
    const onChange = (e) => setWide(e.matches);
    mq.addEventListener('change', onChange);
    const onKey = (e) => {
      if (e.key === 'Escape') {
        e.preventDefault();
        setKeys('');
        return;
      }
      setKeys(keys() + e.key + (e.ctrlKey ? '^' : ''));
    };
    document.addEventListener('keydown', onKey);
    const onScroll = () => setScrolled(Math.round(window.scrollY));
    window.addEventListener('scroll', onScroll, { passive: true });
    onCleanup(() => {
      window.removeEventListener('resize', onResize);
      mq.removeEventListener('change', onChange);
      document.removeEventListener('keydown', onKey);
      window.removeEventListener('scroll', onScroll);
    });
  });

  createEffect(() => {
    document.title = 'Platform ' + count();
    document.documentElement.setAttribute('data-count', String(count()));
    document.body.classList.toggle('odd', count() % 2 === 1);
  });

  function bump() {
    const next = count() + 1;
    setCount(next);
    localStorage.setItem('platform-count', String(next));
    sessionStorage.setItem('platform-last', String(next));
  }

  async function copy() {
    await navigator.clipboard.writeText('copied ' + count());
    setPasted(await navigator.clipboard.readText());
  }

  async function load() {
    const r = await fetch('/data.json');
    const j = await r.json();
    setData(r.status + ' ' + r.ok + ' ' + j.name + ' ' + j.n);
  }

  function animate() {
    requestAnimationFrame(() => setFrames(frames() + 1));
  }

  return (
    <main>
      <h1>Platform</h1>
      <p id="size">{size()}</p>
      <p id="wide">{wide() ? 'wide' : 'narrow'}</p>
      <p id="lang">{navigator.language}</p>
      <button id="bump" onClick={bump}>bump {count()}</button>
      <button id="copy" onClick={copy}>copy</button>
      <button id="load" onClick={load}>load</button>
      <button id="frame" onClick={animate}>frame</button>
      <button id="down" onClick={() => window.scrollTo(0, 400)}>down</button>
      <input id="field" ref={field} onFocus={() => setFocused(document.activeElement === field.current ? 'yes' : 'no')} />
      <p id="keys">{keys()}</p>
      <p id="pasted">{pasted()}</p>
      <p id="data">{data()}</p>
      <p id="frames">{frames()}</p>
      <p id="scrolled">{scrolled()}</p>
      <p id="focused">{focused()}</p>
      <p id="nav">{nav()}</p>
      <div style="height: 2000px">tall</div>
    </main>
  );
}
