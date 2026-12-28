import { useId } from "react";

function Node(props: { depth: number }) {
  const id = useId();
  if (props.depth === 0) {
    return <b id={id}>leaf</b>;
  }
  return (
    <div id={id}>
      <span>a</span>
      <span>b</span>
      <span>c</span>
      <Node depth={props.depth - 1} />
      <span>d</span>
    </div>
  );
}

export default function Fixture() {
  return <Node depth={12} />;
}
