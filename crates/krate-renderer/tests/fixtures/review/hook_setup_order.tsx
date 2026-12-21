import { useEffect, useState } from "react";

function useReport(value: number) {
  useEffect(() => { (window as any).__log.push("hook " + value); }, [value]);
}

export default function Page() {
  const [n, set] = useState(1);
  const doubled = n * 2;
  useEffect(() => { (window as any).__log.push("page " + doubled); }, [doubled]);
  useReport(n);
  return <button id="go" onClick={() => set(n + 1)}>{doubled}</button>;
}
