export default function App({ items }) {
  return (
    <ul className="list" data-x={1}>
      {items.map((it) => <li key={it.id}>{it.label} &amp; more</li>)}
      <Card title="hello" onClick={() => alert("hi")} />
    </ul>
  );
}
