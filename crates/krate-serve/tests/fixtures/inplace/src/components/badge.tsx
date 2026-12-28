'use client';
import { useState } from 'react';
import { useMode } from 'mode-kit';
export function Badge({ id }: any) {
  const { mode } = useMode();
  const [n, setN] = useState(0);
  return <button id={id} onClick={() => setN(n + 1)}>{mode}:{n}</button>;
}
