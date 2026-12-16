import { useState } from "react";

export default function Counter(props: { step?: number; label: string }) {
  const [n, setN] = useState(0);
  const doubled = n * 2;
  return (
    <button className={n > 2 ? "hot" : "cold"} onClick={() => setN(n + (props.step ?? 1))}>
      {props.label}: {n} ({doubled})
    </button>
  );
}
