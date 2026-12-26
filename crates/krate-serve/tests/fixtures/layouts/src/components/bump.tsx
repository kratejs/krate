"use client";
import { useState } from 'react';

export function Bump() {
  const [n, set] = useState(0);
  return <button id="bump" onClick={() => set(n + 1)}>{n}</button>;
}
