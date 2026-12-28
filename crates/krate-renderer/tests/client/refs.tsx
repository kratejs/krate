import { useRef, useState, forwardRef, useImperativeHandle } from "react";

const Field = forwardRef(function Field(props: { label: string }, ref) {
  const input = useRef<HTMLInputElement>(null);
  useImperativeHandle(ref, () => ({ focus: () => input.current?.focus() }), []);
  return <input ref={input} aria-label={props.label} />;
});

export default function Page() {
  const field = useRef<{ focus(): void }>(null);
  const [n, setN] = useState(0);
  return (
    <div ref={(node) => console.log("render", n, !!node)}>
      <Field ref={field} label="name" />
      <button onClick={() => { field.current?.focus(); setN(n + 1); }}>focus</button>
    </div>
  );
}
