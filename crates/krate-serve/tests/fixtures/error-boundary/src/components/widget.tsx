"use client";
import { useState } from "react";

export function Widget() {
  const [n, setN] = useState(0);
  if (n === 1) throw new Error("widget failed");
  return <button id="widget" onClick={() => setN(n + 1)}>{n}</button>;
}
