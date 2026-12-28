import { useEffect, useState } from "react";

function useCounter(start: number) {
  const [n, setN] = useState(start);
  useEffect(() => {
    const t = setInterval(() => setN((x) => x + 1), 1000);
    return () => clearInterval(t);
  }, []);
  return { n, reset: () => setN(start) };
}

export default function Page() {
  const { n, reset } = useCounter(5);
  return <button onClick={reset}>{n}</button>;
}
