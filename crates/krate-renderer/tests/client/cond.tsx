import { useState } from "react";

function Card(props: { title: string; children?: any }) {
  return <section><h2>{props.title}</h2>{props.children}</section>;
}

export default function Page() {
  const [on, setOn] = useState(false);
  const [n, setN] = useState(0);
  if (n > 3) return <p>done</p>;
  return (
    <div>
      {on && <p>on</p>}
      {on ? <Card title="a">x</Card> : <Card title="b">y</Card>}
      {n || "zero"}
      <button onClick={() => setOn(!on)}>flip</button>
      <button onClick={() => setN(n + 1)}>inc</button>
    </div>
  );
}
