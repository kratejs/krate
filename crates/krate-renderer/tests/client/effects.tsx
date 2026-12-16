import { useEffect, useLayoutEffect, useMemo, useCallback, useReducer, useId } from "react";

function reducer(s: number, a: string) {
  return a === "inc" ? s + 1 : s;
}

export default function Page() {
  const [n, dispatch] = useReducer(reducer, 0);
  const id = useId();
  const squared = useMemo(() => n * n, [n]);
  const log = useCallback(() => console.log(n), [n]);
  useEffect(() => {
    log();
    return () => console.log("cleanup");
  }, [log]);
  useLayoutEffect(() => {
    document.title = String(squared);
  });
  return (
    <label htmlFor={id}>
      {squared}
      <input id={id} value={String(n)} onChange={() => dispatch("inc")} />
    </label>
  );
}
