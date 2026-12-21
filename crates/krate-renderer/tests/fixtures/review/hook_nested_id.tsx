import { useId, useRef, useState } from "react";

function sanitize(value: string) {
  return value.replace(/:/g, "");
}

export default function Page() {
  const [n, set] = useState(1);
  const prefix = `item-${sanitize(useId())}-${n}`;
  const initial = useRef(prefix.split("-")[1]);
  return <button id="go" onClick={() => set(n + 1)}>
    {n} {prefix === `item-${initial.current}-${n}` ? "stable" : "changed"}
  </button>;
}
