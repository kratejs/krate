import { useEffect, useRef, useState } from "react";

function useReport(value: number, options = { label: "default " + value }) {
  const initial = useRef(options.label);
  useEffect(() => {
    (window as any).__log.push(initial.current + "/" + options.label);
  }, [options.label]);
}

function useLabel({ label } = { label: "go" }) {
  return label;
}

export default function Page() {
  const [n, set] = useState(1);
  useReport(n);
  useReport(n, n === 2 ? undefined : { label: "given " + n });
  const label = useLabel();
  return <button id="go" onClick={() => set(n + 1)}>{label} {n}</button>;
}
