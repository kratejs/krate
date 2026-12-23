import { createSignal, createRef, onMount, onCleanup } from '@krate/runtime';

// The DOM of compiled logic: nodes made, moved and removed by hand,
// listeners with `once` and `signal`, events dispatched on elements and
// on the window, observers, `innerHTML` round trips, and nodes as keys of
// a Map.
export default function Dom() {
  const [log, setLog] = createSignal('');
  const [seen, setSeen] = createSignal(0);
  const [mutations, setMutations] = createSignal(0);
  const [size, setSize] = createSignal('');
  const [visible, setVisible] = createSignal('');
  const box = createRef();
  const list = createRef();
  const panel = createRef();
  const notes = new Map();
  let made = 0;

  const say = (line) => setLog(log() ? log() + ' | ' + line : line);

  onMount(() => {
    const host = box.current;
    // Capture before bubble, on the element and on the document.
    host.addEventListener('ping', (e) => say('box ' + e.eventPhase + ' ' + e.detail.n));
    document.addEventListener('ping', (e) => say('doc ' + e.eventPhase + ' ' + (e.target === host)), true);
    document.addEventListener('ping', (e) => say('doc bubble ' + (e.currentTarget === document)));
    // Once: heard by the first ping only.
    host.addEventListener('ping', () => say('once'), { once: true });
    // A signal ends a listener.
    const ctl = new AbortController();
    host.addEventListener('ping', () => say('until abort'), { signal: ctl.signal });
    window.addEventListener('krate:hello', (e) => {
      say('window ' + e.detail + ' ' + (e.target === window));
      ctl.abort();
    });

    const mo = new MutationObserver((records) => {
      let n = 0;
      for (const r of records) n += r.type === 'childList' ? 1 : 0;
      setMutations(mutations() + n);
    });
    mo.observe(list.current, { childList: true, subtree: true, attributes: true });

    const ro = new ResizeObserver((entries) => {
      for (const e of entries) setSize(Math.round(e.contentRect.width) + 'x' + Math.round(e.contentRect.height));
    });
    ro.observe(panel.current);
    const io = new IntersectionObserver((entries) => {
      for (const e of entries) setVisible(e.target.id + ':' + e.isIntersecting);
    });
    io.observe(panel.current);

    onCleanup(() => {
      mo.disconnect();
      ro.disconnect();
      io.disconnect();
    });
  });

  function ping() {
    const ok = box.current.dispatchEvent(new CustomEvent('ping', { detail: { n: seen() + 1 }, bubbles: true, cancelable: true }));
    setSeen(seen() + 1);
    say('dispatched ' + ok);
  }

  function hello() {
    window.dispatchEvent(new CustomEvent('krate:hello', { detail: 'hi' }));
  }

  function add() {
    made += 1;
    const li = document.createElement('li');
    li.className = 'made';
    li.dataset.n = String(made);
    li.append('item ' + made, document.createElement('b'));
    li.querySelector('b').textContent = '!';
    list.current.appendChild(li);
    notes.set(li, 'note ' + made);
    say('added ' + list.current.children.length);
  }

  function rotate() {
    const first = list.current.firstElementChild;
    if (first) list.current.append(first);
    const last = list.current.lastElementChild;
    say('rotated ' + (last === first) + ' ' + (notes.get(last) || 'none'));
  }

  function remove() {
    const last = list.current.lastElementChild;
    if (!last) return;
    last.remove();
    say('removed ' + notes.get(last) + ' ' + last.isConnected + ' ' + (last.parentNode === null));
  }

  function html() {
    const p = panel.current;
    p.innerHTML = '<span class="a">one</span><span class="b">two &amp; <i>three</i></span>';
    p.insertAdjacentHTML('beforeend', '<em>four</em>');
    const spans = p.querySelectorAll('span');
    spans.forEach((s) => s.classList.toggle('seen'));
    p.querySelector('.a').replaceWith(document.createTextNode('zero '));
    const copy = p.cloneNode(true);
    say('html ' + spans.length + ' ' + copy.childNodes.length + ' ' + p.innerHTML.length + ' ' + copy.querySelector('i').closest('.b').className);
  }

  function styles() {
    const p = panel.current;
    p.style.setProperty('width', '120px');
    p.style.paddingLeft = '4px';
    p.style.borderBottom = '2px solid red';
    p.setAttribute('aria-label', 'panel');
    p.toggleAttribute('data-open');
    say('style ' + p.style.width + ' ' + p.getAttribute('style') + ' ' + p.hasAttribute('data-open') + ' ' + p.ariaLabel + ' ' + getComputedStyle(p).display);
  }

  // Trees made and dropped: nothing keeps their objects.
  function churn() {
    for (let i = 0; i < 500; i++) {
      const d = document.createElement('div');
      d.innerHTML = '<span>a</span><b>b</b>';
      d.firstChild.dataset.i = String(i);
      panel.current.appendChild(d);
      d.remove();
    }
    say('churned ' + panel.current.querySelectorAll('div').length);
  }

  // A detached document: read, queried, and one of its nodes moved in.
  function parse() {
    const doc = new DOMParser().parseFromString(
      '<title> Parsed  page </title><meta name="src" content="/x.js"><p id="a">alpha <b>beta</b></p><p>gamma</p>',
      'text/html',
    );
    const meta = doc.querySelector('meta[name="src"]');
    const a = doc.getElementById('a');
    say('parsed ' + doc.title + ' ' + (meta && meta.getAttribute('content')) + ' ' + doc.body.children.length + ' ' + doc.head.children.length + ' ' + (a.ownerDocument === document) + ' ' + a.isConnected);
    panel.current.appendChild(a);
    say('moved ' + doc.body.children.length + ' ' + a.isConnected + ' ' + (doc.querySelector('#a') === null));
  }

  function measure() {
    const r = panel.current.getBoundingClientRect();
    say('rect ' + Math.round(r.width) + ' ' + (panel.current.offsetWidth > 0) + ' ' + (document.documentElement.clientWidth > 0));
  }

  return (
    <main>
      <h1>DOM</h1>
      <div id="box" ref={box}>
        <button id="ping" onClick={ping}>ping</button>
      </div>
      <button id="hello" onClick={hello}>hello</button>
      <button id="add" onClick={add}>add</button>
      <button id="rotate" onClick={rotate}>rotate</button>
      <button id="remove" onClick={remove}>remove</button>
      <button id="html" onClick={html}>html</button>
      <button id="styles" onClick={styles}>styles</button>
      <button id="measure" onClick={measure}>measure</button>
      <button id="churn" onClick={churn}>churn</button>
      <button id="parse" onClick={parse}>parse</button>
      <ul id="list" ref={list}></ul>
      <div id="panel" ref={panel}>panel</div>
      <p id="log">{log()}</p>
      <p id="counts">{seen() + ' ' + mutations() + ' ' + size() + ' ' + visible()}</p>
    </main>
  );
}
