import { useState } from "react";

export default function Layout({ children }: { children?: any }) {
  const [open, setOpen] = useState(false);
  return (
    <div class="shell">
      <nav aria-expanded={open}>menu</nav>
      <main>{children}</main>
    </div>
  );
}
