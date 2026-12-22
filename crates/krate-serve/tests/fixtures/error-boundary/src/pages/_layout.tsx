import { useState } from "react";

export default function Layout({ children }: any) {
  const [n, setN] = useState(0);
  return (
    <div>
      <button id="layout" onClick={() => setN(n + 1)}>{n}</button>
      <nav><a id="to-home" href="/">home</a> <a id="to-shop" href="/shop/">shop</a> <a id="to-render" href="/shop/render/">render</a></nav>
      {children}
      <footer id="footer">the end</footer>
    </div>
  );
}
