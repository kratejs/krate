import { useCallback, useMemo, useRef, useState } from "react";

function useAction(n: number) {
  return useCallback(() => n + 1, [n]);
}
function useLabel(n: number) {
  return useMemo(() => "value " + n, [n]);
}
export default function Page() {
  const [n, set] = useState(0);
  const [tick, bump] = useState(0);
  const action = useAction(n);
  const label = useLabel(n);
  const initial = useRef(action);
  return <main>
    <button id="go" onClick={() => set(action())}>{label}</button>
    <button id="tick" onClick={() => bump(tick + 1)}>{tick}</button>
    <output>{initial.current === action ? "same" : "changed"}</output>
  </main>;
}
