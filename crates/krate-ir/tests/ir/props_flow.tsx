import { useState } from "react";
import { extra } from "./extra";

function Field(props: { label: string; value: number; hint?: string; children?: any }) {
  return (
    <label title={props.hint}>
      {props.label}
      <output>{props.value}</output>
      {props.children}
    </label>
  );
}

function Panel({ header, ...rest }: { header: any; [k: string]: any }) {
  return <section {...rest}>{header}<hr /></section>;
}

export default function Page() {
  const [n, setN] = useState(4);
  const [mode, setMode] = useState("a");
  const total = n * 10;
  return (
    <form>
      <Field label="Total" value={total} hint="static hint">
        <small>{mode}</small>
      </Field>
      <Panel header={<h2>{mode === "a" ? "A" : "B"}</h2>} id="p" data-n={n} />
      <div {...extra} className="after-spread" />
      <select value={mode} onChange={(e) => setMode(e.target.value)}>
        <option value="a">A</option>
        <option value="b">B</option>
      </select>
      <textarea value={String(n)} readOnly />
      <input type="checkbox" checked={n > 3} readOnly />
      <div style={{ width: n, color: "red" }} dangerouslySetInnerHTML={{ __html: `<b>${n}</b>` }} />
    </form>
  );
}
