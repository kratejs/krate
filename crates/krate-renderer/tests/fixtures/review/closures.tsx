import { useMemo, useState, useEffect } from 'react';
export default function Page() {
  const [n,set] = useState(0);
  const [later,setLater] = useState(-1);
  const [cleanup,setCleanup] = useState(-1);
  const saved = useMemo(() => () => n, []);
  useEffect(() => () => setCleanup(n), [n]);
  return <button id="go" onClick={() => {
    set(n + 1);
    setTimeout(() => setLater(n), 0);
  }}>{n}/{later}/{cleanup}/{saved()}</button>;
}
