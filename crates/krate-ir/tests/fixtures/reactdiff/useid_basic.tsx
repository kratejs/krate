import { useId } from "react";

function Field(props: { label: string }) {
  const id = useId();
  const hint = useId();
  return (
    <div className="field">
      <label htmlFor={id}>{props.label}</label>
      <input id={id} aria-describedby={hint} />
      <small id={hint}>required</small>
    </div>
  );
}

function Single() {
  const id = useId();
  return <span id={id} />;
}

export default function Fixture() {
  const root = useId();
  return (
    <form id={root}>
      <Field label="Email" />
      <Field label="Name" />
      <Single />
      text sibling
      <Single />
    </form>
  );
}
