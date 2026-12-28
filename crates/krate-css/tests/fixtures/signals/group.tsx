import { createCSSGroup } from '@krate/runtime';

export function MenuGroup() {
  const [open, setOpen] = createCSSGroup(null, { as: 'menu' });
  return (
    <nav>
      <button onClick={() => setOpen('file')}>File</button>
      <button onClick={() => setOpen('edit')}>Edit</button>
      <div showIf={open() === 'file'}>
        <button onClick={() => setOpen(null)}>Close</button>
      </div>
      <div showIf={open() === 'edit'}>
        <button onClick={() => setOpen(undefined)}>Close</button>
      </div>
      <div showIf={open() === ''}>closed</div>
    </nav>
  );
}

export function AccordionGroup() {
  const [item, setItem] = createCSSGroup('one', ['one', 'two'], { as: 'accordion', anchor: 'right' });
  return (
    <div>
      <button onClick={() => setItem('one')}>One</button>
      <button onClick={() => setItem('two')}>Two</button>
      <button onClick={() => setItem('three')}>Three</button>
      <section showIf={item() === 'one'}>one</section>
      <section showIf={item() === 'two'}>two</section>
    </div>
  );
}

export function DialogGroup() {
  const [d, setD] = createCSSGroup(undefined, { as: 'dialog' });
  return (
    <div>
      <button onClick={() => setD('open')}>Open</button>
      <div showIf={d() === 'open'} role="dialog">
        <button onClick={() => setD(null)}>x</button>
      </div>
    </div>
  );
}

export function PopoverGroup() {
  const [p, setP] = createCSSGroup('', { as: 'popover', transition: true });
  return (
    <div>
      <span onClick={() => setP('tip')}>?</span>
      <div showIf={p() === 'tip'}>tip</div>
    </div>
  );
}

export function ModalGroup() {
  const [m, setM] = createCSSGroup(null, { as: 'modal', aria: { role: 'button' } });
  return (
    <div>
      <li onClick={() => setM('a')}>a</li>
      <div showIf={m() === 'a'}>a</div>
    </div>
  );
}

export function NavGroup() {
  const [n, setN] = createCSSGroup(null, { as: 'nav', anchor: 'bottom-end' });
  return (
    <div>
      <button onClick={() => setN('docs')}>Docs</button>
      <div showIf={n() === 'docs'}>docs</div>
      <div showIf={n() !== 'docs'}>not docs</div>
    </div>
  );
}

export function MenubarGroup() {
  const [mb, setMb] = createCSSGroup(7, { as: 'menubar' });
  return (
    <div>
      <button onClick={() => setMb(8)}>8</button>
      <div showIf={mb() === 7}>7</div>
    </div>
  );
}

export function GroupBadInitial() {
  const [g, setG] = createCSSGroup(someValue);
  return <div onClick={() => setG('a')}>g</div>;
}
