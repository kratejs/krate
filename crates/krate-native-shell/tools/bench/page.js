// What the benchmarks do inside a page: the same script in every engine.
(() => {
  const $ = (id) => document.getElementById(id);
  const rest = (ms) => new Promise((done) => setTimeout(done, ms));
  // The end of the next frame: a task after the animation callbacks, which
  // comes when styles, layout and drawing in this thread are done.
  const drawn = () => new Promise((done) => requestAnimationFrame(() => setTimeout(done, 0)));
  // Post-render task without timer clamping for WebView paint boundaries.
  const afterRenderTask = (fn) => {
    if (typeof MessageChannel === 'function') {
      const ch = new MessageChannel();
      ch.port1.onmessage = () => {
        ch.port1.close();
        ch.port2.close();
        fn();
      };
      ch.port2.postMessage(null);
      return;
    }
    setTimeout(fn, 0);
  };
  const afterPaint = () => new Promise((done) => {
    requestAnimationFrame(() => afterRenderTask(() => done(performance.timeOrigin + performance.now())));
  });
  const item = (i) => {
    const li = document.createElement('li');
    li.textContent = 'Item ' + i;
    li.className = 'item';
    return li;
  };
  const type = (field, c) => {
    field.value += c;
    field.dispatchEvent(new InputEvent('input', { bubbles: true, data: c, inputType: 'insertText' }));
  };
  let was;
  const ops = {
    clicks: {
      run: () => { const b = $('count'); for (let i = 0; i < 1000; i++) b.click(); },
      check: () => Number($('counted').textContent) % 1000 === 0 && Number($('seen').textContent) === 2 * Number($('counted').textContent),
    },
    typing: {
      before: () => { $('field').value = ''; type($('field'), ''); },
      run: () => { const f = $('field'); for (let i = 0; i < 200; i++) type(f, 'a'); },
      check: () => $('typed').textContent.length === 200,
    },
    nodes: {
      before: () => { $('raw').textContent = ''; },
      run: () => { const to = $('raw'); for (let i = 0; i < 1000; i++) to.appendChild(item(i)); },
      check: () => $('raw').childNodes.length === 1000,
      after: () => { $('raw').textContent = ''; },
    },
    rows: {
      run: () => $('fill').click(),
      check: () => $('rows').children.length === 1000,
      after: () => $('empty').click(),
    },
    dialog: {
      run: () => $('open').click(),
      check: () => $('dialog').open,
      after: () => $('dialog').close(),
    },
    // Changes the colours of the whole page.
    theme: {
      before: () => { was = getComputedStyle(document.body).backgroundColor; },
      run: () => {
        const root = document.documentElement;
        root.setAttribute('data-theme', root.getAttribute('data-theme') === 'dark' ? 'light' : 'dark');
      },
      check: () => getComputedStyle(document.body).backgroundColor !== was,
    },
    // Changes what one rule gives to every paragraph and cell.
    toggle: {
      before: () => {
        if (!$('bench-style')) {
          const style = document.createElement('style');
          style.id = 'bench-style';
          style.textContent = '.benched p, .benched td { color: #123456 }';
          document.head.append(style);
        }
        was = getComputedStyle(document.querySelector('td')).color;
      },
      run: () => document.body.classList.toggle('benched'),
      check: () => getComputedStyle(document.querySelector('td')).color !== was,
    },
  };
  const bench = {
    async measure(name, times) {
      const op = ops[name];
      const out = [];
      for (let i = 0; i < times; i++) {
        op.before?.();
        await drawn();
        await rest(60);
        const t0 = performance.now();
        op.run();
        const t1 = performance.now();
        void document.body.offsetHeight;
        void getComputedStyle(document.body).color;
        const t2 = performance.now();
        const ok = op.check();
        const t3 = performance.now();
        await drawn();
        const t4 = performance.now();
        out.push({ script: t1 - t0, layout: t2 - t1, frame: t4 - t3, total: t2 - t0 + (t4 - t3), ok });
        op.after?.();
      }
      return out;
    },
    // Scrolls the page at `rate` pixels a second, down and up again, and keeps
    // when the animation frames came. With `recordPaints`, also records a
    // post-render timestamp after each animation frame for WebView runs.
    scroll(rate, ms, recordPaints = false) {
      const times = [];
      const paints = [];
      const end = () => document.documentElement.scrollHeight - innerHeight;
      const max = end();
      let start = 0;
      const step = () => {
        const now = performance.now();
        start ||= now;
        times.push(now);
        const way = (rate * (now - start)) / 1000;
        const lap = Math.floor(way / max);
        scrollTo({ top: lap % 2 ? max - (way % max) : way % max, behavior: 'instant' });
        const last = !(now - start < ms);
        if (recordPaints) {
          afterRenderTask(() => {
            const stamped = performance.timeOrigin + performance.now();
            if (!paints.length || stamped > paints[paints.length - 1]) paints.push(stamped);
            if (last) bench.paintTimes = paints;
          });
        }
        if (!last) requestAnimationFrame(step);
        else bench.times = times;
      };
      bench.times = null;
      bench.paintTimes = null;
      requestAnimationFrame(step);
      return max;
    },
    // Start each scroll step on an absolute deadline. A late timer skips elapsed
    // slots instead of running several updates back to back to make up for them.
    // With `recordFrames`, observes animation-frame paint completions alongside
    // the deadline schedule for engines without KRATE_FRAME_LOG.
    pacedScroll(hz, ticks, rate, recordFrames = false) {
      return new Promise((done) => {
        const start = performance.now();
        const updates = [];
        const paints = [];
        let slot = 0;
        let active = recordFrames;
        let rafId = 0;
        const recordPaint = (onDone) => {
          afterRenderTask(() => {
            const stamped = performance.timeOrigin + performance.now();
            if (!paints.length || stamped > paints[paints.length - 1]) paints.push(stamped);
            if (onDone) onDone();
          });
        };
        const frame = () => {
          if (!active) return;
          recordPaint();
          rafId = requestAnimationFrame(frame);
        };
        if (recordFrames) rafId = requestAnimationFrame(frame);
        function step() {
          const elapsed = performance.now() - start;
          const delay = (slot * 1000) / hz - elapsed;
          if (delay > 0) {
            setTimeout(step, Math.ceil(delay));
            return;
          }
          slot = Math.max(slot, Math.min(ticks - 1, Math.floor((elapsed * hz) / 1000)));
          updates.push([slot, elapsed]);
          scrollTo({ top: Math.round((++slot * rate) / hz), behavior: 'instant' });
          if (slot === ticks) {
            const result = { start_epoch_ms: performance.timeOrigin + start, updates };
            if (!recordFrames) {
              done(result);
              return;
            }
            active = false;
            if (typeof cancelAnimationFrame === 'function') cancelAnimationFrame(rafId);
            requestAnimationFrame(() => recordPaint(() => done({ ...result, paint_epoch_ms: paints })));
          } else {
            setTimeout(step, Math.max(0, Math.ceil((slot * 1000) / hz + start - performance.now())));
          }
        }
        step();
      });
    },
    frames(ms) {
      const times = [];
      const step = () => {
        times.push(performance.now());
        if (times.at(-1) - times[0] < ms) requestAnimationFrame(step);
        else bench.times = times;
      };
      bench.times = null;
      requestAnimationFrame(step);
    },
    // Process-local inputs for desktop.py. The timestamp lives on the same
    // clock as the frame log and excludes the control channel round trip.
    input(name) {
      const at = () => performance.timeOrigin + performance.now();
      const click = (id, check) => {
        const button = $(id);
        const start = at();
        button.click();
        return { start, ok: check() };
      };
      switch (name) {
        case 'click': {
          const next = Number($('counted').textContent) + 1;
          return click('count', () => Number($('counted').textContent) === next && Number($('seen').textContent) === 2 * next);
        }
        case 'menu': return click('more', () => !!$('menu'));
        case 'dismiss': return click('more', () => !$('menu'));
        case 'dialog': return click('open', () => $('dialog').open);
        case 'close': return click('close', () => !$('dialog').open);
        case 'key':
        case 'burst200': {
          const field = $('field');
          const count = name === 'key' ? 1 : 200;
          const expected = field.value + 'a'.repeat(count);
          const start = at();
          for (let i = 0; i < count; i++) type(field, 'a');
          return { start, ok: field.value === expected && $('typed').textContent === expected };
        }
        default: throw new Error('unknown input: ' + name);
      }
    },
    // Process-local input for WebView benchmarking: dispatches the same DOM
    // action and waits for the post-rAF render task in the same clock domain.
    inputAndPaint(name) {
      const event = bench.input(name);
      if (!event.ok) return Promise.resolve(event);
      return afterPaint().then((end) => ({ ...event, end }));
    },
    watch(count) {
      bench.reached = 0;
      $('field').addEventListener('input', () => {
        if ($('field').value.length >= count && !bench.reached) {
          setTimeout(() => { bench.reached = performance.timeOrigin + performance.now(); });
        }
      });
    },
    box(id) {
      const r = $(id).getBoundingClientRect();
      return [Math.round(r.x), Math.round(r.y), Math.round(r.width), Math.round(r.height)];
    },
  };
  globalThis.krateBench = bench;
  return true;
})()
