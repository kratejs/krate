import { useState } from "react";

function List({ items }: { items: string[] }) {
  return <ul>{items.map((count) => <li>{count}</li>)}</ul>;
}

export default function Page() {
  const [count, setCount] = useState(1);
  const label = (() => { const count = 5; return `n${count}`; })();
  return (
    <div>
      <p>{label}</p>
      <List items={["x", "y"]} />
      <List items={[String(count)]} />
      {[0, 1].map((count) => <i>{count}</i>)}
    </div>
  );
}
