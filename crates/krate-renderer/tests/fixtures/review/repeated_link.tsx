import { useState } from "react";

function NavLink({ children }) {
  // Like the built-in Link, read children eagerly during a DOM mount.
  void children;
  return <a href="#nav">{children}</a>;
}

export default function Page() {
  const [open, show] = useState(false);
  const [hits, setHits] = useState(0);
  const nav = <NavLink>
    <strong onClick={e => { e.preventDefault(); setHits(n => n + 1); }}>Home</strong>
    <small>Start here</small>
  </NavLink>;
  return <main>
    <button id="open" onClick={() => show(true)}>Show</button>
    <output>{hits}</output>
    {open && <section id="nav">
      <aside id="first">{nav}</aside>
      <aside id="second">{nav}</aside>
    </section>}
  </main>;
}
