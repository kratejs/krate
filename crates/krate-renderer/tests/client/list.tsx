import { useState } from "react";

export default function Todos() {
  const [items, setItems] = useState([{ id: 1, text: "a", done: false }]);
  return (
    <ul>
      {items.map((t) => (
        <li key={t.id} className={t.done ? "done" : ""} onClick={() => setItems(items.filter((x) => x.id !== t.id))}>
          {t.text}
        </li>
      ))}
      {items.map((t, i) => {
        const label = i + ": " + t.text;
        return <li key={t.id}>{label}</li>;
      })}
    </ul>
  );
}
