import { useState } from 'react';
import { usePathname } from '@krate/runtime';
export default function Root({ children }) {
  const [n, setN] = useState(0);
  const path = usePathname();
  return (
    <div class="app">
      <nav>
        <Link href="/">Home</Link>
        <Link href="/about">About</Link>
        <button id="layout-count" onClick={() => setN(n + 1)}>{n}</button>
        <span id="path">{path}</span>
      </nav>
      <main id="children">{children}</main>
    </div>
  );
}
