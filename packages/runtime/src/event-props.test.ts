import { expect, test, vi } from 'vitest';
import { cloneElement, markSlottable, Slot } from './class-helpers.js';
import { adoptValue, h, krateCustomProp, krateSpread, withVNodes } from './dom.js';
import { Image, jsx, Link, renderToString } from './server.js';
import { createSignal, krateFlushSync } from './signal.js';

test('drops event attributes on native and custom elements and slots', () => {
  for (const tag of ['button', 'my-button']) {
    const el = h(tag, { onClick: 'bad()', ONLOAD: true, 'on-foo': 'ok' }) as Element;
    expect(el.getAttributeNames()).toEqual(['on-foo']);
    el.setAttribute('onclick', 'bad()');
    Slot({ children: el, ONCLICK: null, onFocus: 'bad()' });
    expect(el.getAttributeNames()).toEqual(['on-foo']);
  }
  const custom = document.createElement('my-button');
  expect(krateCustomProp(custom, 'ONCLICK', 'bad()')).toBe(true);
  expect(custom.hasAttribute('onclick')).toBe(false);
});

test('removes inline handlers when adopting existing elements', () => {
  const parent = document.createElement('div');
  parent.innerHTML = '<button onclick="bad()" onfocus="bad()" onblur="bad()"></button>';
  const el = parent.firstChild as Element;
  const vnode = withVNodes(() => h('button', { onClick: 'bad()', onFocus: vi.fn() }));
  adoptValue(vnode, { parent, next: el });
  expect(parent.firstChild).toBe(el);
  expect(el.getAttributeNames()).toEqual([]);
});

test('replaces spread handlers across casing changes and removes stale listeners', () => {
  const el = document.createElement('button');
  document.body.append(el);
  const fn = vi.fn();
  const [props, update] = createSignal<Record<string, unknown>>({});
  krateSpread(el, props);
  try {
    for (const value of ['bad()', null, undefined, true, {}]) {
      update({ onClick: fn });
      krateFlushSync();
      update({ ONCLICK: fn });
      krateFlushSync();
      el.click();
      expect(fn).toHaveBeenCalledOnce();
      fn.mockClear();
      el.setAttribute('onclick', 'bad()');
      update({ ONCLICK: value });
      krateFlushSync();
      expect(el.hasAttribute('onclick')).toBe(false);
      el.click();
      expect(fn).not.toHaveBeenCalled();
    }
    update({ onclick: fn });
    krateFlushSync();
    update({});
    krateFlushSync();
    el.click();
    expect(fn).not.toHaveBeenCalled();
  } finally {
    el.remove();
  }
});

test('omits mixed-case and boolean event props from server HTML', () => {
  const props = { onclick: true, ONCLICK: 'bad()', onFocus: 'bad()', oNload: 'bad()' };
  for (const node of [jsx('button', props), Link({ href: '/', ...props }), Image(props)]) {
    expect(renderToString(node)).not.toMatch(/\son[a-z]/i);
  }
});

test('cloneElement replaces children from props unless explicit children win', () => {
  const node = document.createElement('span');
  node.textContent = 'old';
  cloneElement(node, { children: ['new', null, false, 2] });
  expect(node.textContent).toBe('new2');
  cloneElement(node, { children: 'ignored' }, 'last');
  expect(node.textContent).toBe('last');
  cloneElement(node, { children: undefined });
  expect(node.textContent).toBe('');
});

test('Slot keeps sibling order and applies props only to the marked child', () => {
  const button = document.createElement('button');
  button.textContent = 'draft';
  const prefix = document.createElement('span');
  prefix.textContent = 'Save ';
  const slot = Slot({ children: [[prefix], markSlottable(button), '!'], class: 'merged' });
  expect(slot).toBe(button);
  expect(button.textContent).toBe('Save draft!');
  expect(button.className).toBe('merged');
  expect(prefix.className).toBe('');
});
