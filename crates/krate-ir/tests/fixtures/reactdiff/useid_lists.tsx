import { useId } from "react";

function Item(props: { label: string }) {
  const id = useId();
  return <li id={id}>{props.label}</li>;
}

export default function Fixture() {
  const rows = ["a", "b", "c"];
  const groups = [
    ["x", "y"],
    ["z"],
  ];
  return (
    <div>
      <ul>
        {rows.map((r) => (
          <Item key={r} label={r} />
        ))}
      </ul>
      <ul>
        <Item label="first" />
        {rows.map((r) => (
          <Item label={r} />
        ))}
        <Item label="last" />
      </ul>
      <ol>{groups.map((g) => g.map((x) => <Item key={x} label={x} />))}</ol>
      <ol>{[null, <Item key="after-hole" label="after" />]}</ol>
    </div>
  );
}
