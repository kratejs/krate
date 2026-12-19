"use client";
import { useState } from "react";
import { usePathname } from "@krate/runtime";
export function ShellFrame({ children }: { children: any }) {
  const [n, setN] = useState(0);
  const path = usePathname();
  return <div class="frame"><button id="bump" onClick={() => setN(n + 1)}>bump {n}</button><nav data-path={path}><a id="nav-a" href="/ws/bot/a/" data-krate-link>a</a><a id="nav-m" href="/ws/bot/m/" data-krate-link>m</a><a id="nav-c" href="/ws/c/" data-krate-link>c</a></nav><main id="main">{children}</main></div>;
}
