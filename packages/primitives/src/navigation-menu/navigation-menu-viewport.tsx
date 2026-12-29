import { onCleanup, onMount, Slot } from '@krate/runtime';
import { composeRefs, type PartProps } from '../foundation/core';

export function NavigationMenuViewport(props: PartProps & { forceMount?: boolean }) {
  const { asChild, forceMount, class: cls, className, ref, children, ...rest } = props;
  let el: HTMLElement | null = null;

  onMount(() => {
    const nav = el?.closest<HTMLElement>('[data-kz=nav]');
    if (!nav || !el) return;
    let lastIndex = -1;
    function sync() {
      if (!nav || !el) return;
      const panels = Array.from(nav.querySelectorAll<HTMLElement>('[data-ka=p]'));
      const openIdx = panels.findIndex((p) => p.dataset.state === 'open');
      const openPanel = openIdx !== -1 ? panels[openIdx] : null;
      el.dataset.state = openPanel ? 'open' : 'closed';
      el.hidden = !openPanel && !forceMount;
      if (openPanel) {
        const rect = openPanel.getBoundingClientRect();
        el.style.setProperty('--krate-navigation-menu-viewport-width', rect.width + 'px');
        el.style.setProperty('--krate-navigation-menu-viewport-height', rect.height + 'px');
        if (lastIndex !== -1 && lastIndex !== openIdx) {
          openPanel.dataset.motion = openIdx > lastIndex ? 'from-end' : 'from-start';
          const prev = panels[lastIndex];
          if (prev) prev.dataset.motion = openIdx > lastIndex ? 'to-start' : 'to-end';
        }
        lastIndex = openIdx;
      } else {
        lastIndex = -1;
      }
    }
    sync();
    nav.addEventListener('kratesync', sync);
    onCleanup(() => nav.removeEventListener('kratesync', sync));
  });

  const mergedRef = composeRefs(ref, (node: Element | null) => {
    el = node as HTMLElement | null;
  });
  const fullClass = "krate-navigation-menu-viewport" + (cls ? " " + cls : "") + (className ? " " + className : "");
  const attrs = {
    ...rest,
    ref: mergedRef,
    class: fullClass,
    'data-force-mount': forceMount ? 'true' : undefined,
    'data-state': 'closed',
  };
  if (asChild) return <Slot {...attrs}>{children}</Slot>;
  return <div {...attrs}>{children}</div>;
}
