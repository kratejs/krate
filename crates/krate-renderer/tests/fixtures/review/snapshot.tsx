import { useCallback, useState } from 'react';
export default function Page() {
  const [n, set] = useState(0);
  const first = useCallback(() => n, []);
  const pair = useCallback(() => n, [Math.floor(n / 2)]);
  return <button id="go" onClick={() => set(n + 1)}>{n}/{first()}/{pair()}</button>;
}
