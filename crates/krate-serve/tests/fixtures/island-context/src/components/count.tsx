'use client';
import { createContext, useContext, useState } from 'react';
const CountContext = createContext<{ n: number; bump: () => void } | null>(null);
export function CountProvider({ children }: { children: any }) {
  const [n, setN] = useState(0);
  return <CountContext.Provider value={{ n, bump: () => setN((v) => v + 1) }}>{children}</CountContext.Provider>;
}
export function useCount() {
  const c = useContext(CountContext);
  if (!c) throw new Error('useCount must be used within CountProvider');
  return c;
}
export function BumpButton() {
  const { n, bump } = useCount();
  return <button id="bump" onClick={bump}>bump {n}</button>;
}
