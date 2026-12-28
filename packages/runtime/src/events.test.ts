import { describe, it, expect, beforeEach } from 'vitest';
import { krateOn, krateControl } from './events';
import { createSignal } from './signal';


function setup(html: string): HTMLElement {
  document.body.innerHTML = '<div id="root">' + html + '</div>';
  return document.getElementById('root')!;
}

function $(sel: string): HTMLElement {
  return document.querySelector(sel) as HTMLElement;
}

function fire(el: EventTarget, type: string, init: EventInit = { bubbles: true, cancelable: true }): Event {
  const e = new Event(type, init);
  el.dispatchEvent(e);
  return e;
}

describe('delegated events', () => {
  beforeEach(() => {
    document.body.innerHTML = '';
  });

  it('runs capture handlers top-down, then bubble handlers bottom-up', () => {
    setup('<div id="a"><div id="b"><button id="c">x</button></div></div>');
    const log: string[] = [];
    for (const id of ['a', 'b', 'c']) {
      krateOn($('#' + id), 'onClickCapture', () => log.push(id + ':capture'));
      krateOn($('#' + id), 'onClick', () => log.push(id + ':bubble'));
    }
    $('#c').click();
    expect(log).toEqual(['a:capture', 'b:capture', 'c:capture', 'c:bubble', 'b:bubble', 'a:bubble']);
  });
});

describe('the path of an event', () => {
  beforeEach(() => {
    document.body.innerHTML = '';
  });

  // Counts the reads of an element's handler table, one for each walk past it.
  function countWalks(el: Element): () => number {
    const node = el as Element & { __kh?: object };
    let table = node.__kh;
    let reads = 0;
    Object.defineProperty(node, '__kh', {
      configurable: true,
      get: () => (reads++, table),
      set: (v: object) => { table = v; },
    });
    return () => reads;
  }

  it('is walked once when nothing captures, and twice once something does', () => {
    setup('<div id="a"><button id="b">x</button></div>');
    const log: string[] = [];
    krateOn($('#b'), 'onAuxClick', () => log.push('bubble'));
    const walks = countWalks($('#a'));
    fire($('#b'), 'auxclick');
    expect(walks()).toBe(1);
    krateOn($('#a'), 'onAuxClickCapture', () => log.push('capture'));
    log.length = 0;
    const before = walks();
    fire($('#b'), 'auxclick');
    expect(log).toEqual(['capture', 'bubble']);
    expect(walks() - before).toBe(2);
  });

  it('gives handlers the current target, native fields and stopped propagation', () => {
    setup('<div id="a"><button id="b">x</button></div>');
    const seen: unknown[] = [];
    krateOn($('#a'), 'onClick', () => seen.push('not reached'));
    krateOn($('#b'), 'onClick', (e) => {
      seen.push(e.currentTarget, e.button, e.isPropagationStopped());
      e.stopPropagation();
      seen.push(e.isPropagationStopped(), Object.keys(e).slice(0, 5).join(","));
    });
    ($('#b') as HTMLButtonElement).click();
    expect(seen).toEqual([$('#b'), 0, false, true, 'type,target,currentTarget,nativeEvent,defaultPrevented']);
  });
});

describe('controlled form controls', () => {
  it('restores a controlled text input when the handler does not update state', async () => {
    setup('<input id="i" value="a">');
    const i = $('#i') as HTMLInputElement;
    const [v] = createSignal('a');
    krateControl(i, 'value', () => v());
    krateOn(i, 'onChange', () => {});
    i.value = 'ab';
    fire(i, 'input');
    expect(i.value).toBe('a');
  });
});
