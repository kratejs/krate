import { useState } from 'react';
export default function Page() {
  const [n, set] = useState(0);
  const open = () => set(1);
  const save = () => set(2);
  return <button id="go" onClickCapture={n === 0 ? open : n === 1 ? save : undefined}>{n}</button>;
}
