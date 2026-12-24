// Runs before the page's scripts in both engines: writes down the events of editing,
// selection, the clipboard and dragging, and tells what is selected.
(() => {
  const name = (node) => {
    if (node === null || node === undefined) return 'null';
    if (node === window) return 'window';
    if (node === document) return 'document';
    if (node.nodeType === 1 && node.id) return `#${node.id}`;
    if (node === document.body) return 'body';
    if (node === document.documentElement) return 'html';
    const p = node.parentNode;
    if (p === null) return node.nodeType === 3 ? '(text)' : '(detached)';
    return `${name(p)}/${[...p.childNodes].indexOf(node)}`;
  };
  const log = [];
  let changed = 0;
  let dragged = '';
  const field = (el) => el && (el.localName === 'textarea' || (el.localName === 'input' && el.selectionStart !== null && el.selectionStart !== undefined));
  const text = (v) => (v === null || v === undefined ? 'null' : JSON.stringify(v));
  const transfer = (d) => (d ? `[${[...d.types].join(' ')}]` : 'null');
  const KINDS = {
    keys: ['keydown', 'keypress', 'keyup'],
    edit: ['beforeinput', 'input', 'change', 'select', 'compositionstart', 'compositionupdate', 'compositionend'],
    clip: ['copy', 'cut', 'paste', 'beforecopy', 'beforecut', 'beforepaste'],
    drag: ['dragstart', 'drag', 'dragenter', 'dragover', 'dragleave', 'drop', 'dragend'],
    mouse: ['pointerdown', 'mousedown', 'pointerup', 'mouseup', 'click', 'dblclick', 'contextmenu', 'pointercancel', 'selectstart'],
    focus: ['focus', 'blur', 'focusin', 'focusout'],
    submit: ['submit', 'reset', 'invalid'],
  };
  const write = (ev) => {
    let s = `${ev.type} ${name(ev.target)}`;
    if (ev instanceof InputEvent) {
      s += ` ${ev.inputType} ${text(ev.data)}`;
      if (ev.dataTransfer) s += ` ${transfer(ev.dataTransfer)}`;
      if (ev.isComposing) s += ' composing';
      if (ev.type === 'beforeinput') {
        s += ev.cancelable ? '' : ' fixed';
        if (window.__ranges) s += ` {${ev.getTargetRanges().map((r) => `${name(r.startContainer)}:${r.startOffset}-${name(r.endContainer)}:${r.endOffset}`)}}`;
      }
    } else if (ev instanceof ClipboardEvent) s += ` ${transfer(ev.clipboardData)}`;
    else if (ev instanceof DragEvent) {
      s += ` ${transfer(ev.dataTransfer)} ${ev.dataTransfer && ev.dataTransfer.effectAllowed} ${ev.dataTransfer && ev.dataTransfer.dropEffect}`;
      if (ev.relatedTarget) s += ` from ${name(ev.relatedTarget)}`;
    } else if (ev instanceof KeyboardEvent) s += ` ${ev.key}`;
    else if (ev.type === 'click' || ev.type === 'mousedown' || ev.type === 'mouseup' || ev.type === 'dblclick') s += ` ${ev.detail}`;
    if (!ev.isTrusted) s += ' script';
    return s;
  };
  window.__record = (...kinds) => {
    for (const k of kinds) {
      for (const type of KINDS[k] || [k]) {
        window.addEventListener(type, (ev) => {
          const s = write(ev);
          // Where the source hears of it among the others depends on the clock.
          if (ev.type === 'drag') {
            dragged = s;
            return;
          }
          // How often these come depends on the pointer and the clock.
          if (ev.type === 'dragover' && log[log.length - 1] === s) return;
          log.push(s);
        }, true);
      }
    }
  };
  document.addEventListener('selectionchange', () => changed++);
  window.__note = (s) => log.push(String(s));
  const place = (sel) => {
    if (!sel || sel.rangeCount === 0) return 'none';
    const a = `${name(sel.anchorNode)}:${sel.anchorOffset}`;
    return sel.isCollapsed ? a : `${a} ${name(sel.focusNode)}:${sel.focusOffset} ${text(sel.toString())}`;
  };
  window.__state = (what) => {
    const out = { log: log.splice(0) };
    // Whether it was told, not how often: the browser joins several into one.
    if (!what.quiet) out.told = changed > 0;
    changed = 0;
    if (dragged !== '') out.drag = dragged;
    dragged = '';
    const active = document.activeElement;
    out.focus = name(active);
    if (field(active)) out.field = `${text(active.value)} ${active.selectionStart}-${active.selectionEnd} ${active.selectionDirection}`;
    else if (active && 'value' in active && active.localName !== 'li') out.field = text(active.value);
    if (!field(active)) out.selection = place(getSelection());
    if (what.html) out.html = [...document.querySelectorAll(what.html)].map((e) => e.innerHTML).join('\n');
    if (what.values) out.values = [...document.querySelectorAll(what.values)].map((e) => (e.localName === 'select' ? [...e.selectedOptions].map((o) => o.value).join(',') : e.value));
    // Evaluate the scenario expression inside the recorded document.
    // oxlint-disable-next-line eslint/no-eval
    if (what.also) out.also = (0, eval)(what.also);
    return out;
  };
  // The place of a character, for the pointer.
  window.__point = (sel, offset) => {
    const el = document.querySelector(sel);
    if (offset === undefined) {
      const r = el.getBoundingClientRect();
      return [r.left + r.width / 2, r.top + r.height / 2];
    }
    const walk = document.createTreeWalker(el, 4);
    let left = offset;
    for (let t = walk.nextNode(); t !== null; t = walk.nextNode()) {
      if (left < t.length || (left === t.length && t.length > 0)) {
        const r = document.createRange();
        const end = left === t.length;
        r.setStart(t, end ? left - 1 : left);
        r.setEnd(t, end ? left : left + 1);
        const b = r.getClientRects()[0] || r.getBoundingClientRect();
        const rtl = getComputedStyle(t.parentElement).direction === 'rtl';
        const first = rtl ? b.right - 1 : b.left + 1;
        const last = rtl ? b.left + 1 : b.right - 1;
        return [end ? last : first, b.top + b.height / 2];
      }
      left -= t.length;
    }
    return null;
  };
})();
