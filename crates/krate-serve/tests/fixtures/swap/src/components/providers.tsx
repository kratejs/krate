"use client";
import { useEffect, useState } from "react";
export function Providers({ children }: { children: any }) {
  const [n] = useState(1);
  useEffect(() => { (window as any).__providers = ((window as any).__providers || 0) + 1; }, []);
  return <>{children}<section id="toaster" data-n={n} /></>;
}
