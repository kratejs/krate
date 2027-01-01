import { useState } from "react";

function Or({ children }) {
  const [n, set] = useState(0);
  return <button id="or" onClick={() => set(n + 1)}>{children || <b>none</b>}{n}</button>;
}
function Given({ children }) {
  return <p>{children ? <i>{children}</i> : "none"}</p>;
}
function Around({ children }) {
  return <Given>{children}</Given>;
}
export default function Page() {
  const [name, setName] = useState("");
  const [on, setOn] = useState(false);
  return <main>
    <Or>{name}</Or>
    <Given>{name}</Given>
    <Around>{on && <u>on</u>}</Around>
    <Around>{name}</Around>
    <button id="name" onClick={() => setName(name ? "" : "text")}>name</button>
    <button id="on" onClick={() => setOn(!on)}>on</button>
  </main>;
}
