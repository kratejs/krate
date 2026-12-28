import { useState, useContext, createContext, useRef } from "react";

const Theme = createContext("light");

function Label({ text, count }: { text: string; count: number }) {
  const theme = useContext(Theme);
  return <span className={theme}>{text}: {count}</span>;
}

function Counter({ start = 0, children }: { start?: number; children?: any }) {
  const [count, setCount] = useState(start);
  const [items, setItems] = useState(["a", "b"]);
  const doubled = count * 2;
  const ref = useRef(null);
  return (
    <div ref={ref} className={count > 0 ? "on" : "off"} data-static="x">
      <button onClick={() => setCount(count + 1)}>+</button>
      <Label text="Count" count={doubled} />
      {count > 5 && <p>big</p>}
      {count > 5 ? <b>yes</b> : <i>no</i>}
      <ul>{items.map((it) => <li key={it}>{it}</li>)}</ul>
      {children}
      <p>{1 + 2} static</p>
    </div>
  );
}

export default function Page() {
  const [mode, setMode] = useState("dark");
  return (
    <Theme.Provider value={mode}>
      <main>
        <Counter start={3}><em>slot content</em></Counter>
        <Label text="Plain" count={1} />
      </main>
    </Theme.Provider>
  );
}
