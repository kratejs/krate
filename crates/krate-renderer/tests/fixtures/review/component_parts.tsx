import { createContext, useContext, useEffect, useState } from "react";

const Open = createContext({ open: false, set: (_: boolean) => {} });

function Panel({ children, ...rest }) {
  const [open, set] = useState(false);
  return <section {...rest}><Open.Provider value={{ open, set }}>{children}</Open.Provider></section>;
}
function PanelTitle({ children }) {
  const { open, set } = useContext(Open);
  return <button id="title" aria-expanded={open} onClick={() => set(!open)}>{children}</button>;
}
function PanelBody({ children }) {
  const { open } = useContext(Open);
  useEffect(() => { (window as any).__log.push("open " + open); }, [open]);
  return open ? <div id="body">{children}</div> : null;
}
Panel.Root = Panel;
Panel.Title = PanelTitle;
Panel.Body = PanelBody;
Panel.displayName = "Panel";

export default function Page() {
  const [items, set] = useState([1, 2, 3]);
  return <main>
    <Panel.Root data-name="panel">
      <Panel.Title>Title {items.length}</Panel.Title>
      <Panel.Body><b>{items.join()}</b></Panel.Body>
    </Panel.Root>
    <select id="pick">{items.map((n) => <option key={n} value={n}>{n}</option>)}</select>
    <ol>{items.map((n) => <li key={n}>{n}</li>)}</ol>
    <button id="none" onClick={() => set([])}>none</button>
    <button id="back" onClick={() => set([4, 3, 1, 5])}>back</button>
    <button id="turn" onClick={() => set([...items].reverse())}>turn</button>
  </main>;
}
