'use client';
import { useState } from 'react';
export function Box({ children }: any) {
  const [n, setN] = useState(0);
  return <section id="box"><p id="own-a" onClick={() => setN(n + 1)}>own {n}</p><div id="inner"><p id="own-b">before</p>{children}<p id="own-c">after</p></div></section>;
}
