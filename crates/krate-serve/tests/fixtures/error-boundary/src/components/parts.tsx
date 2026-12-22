import { createContext, useContext, useEffect, useState } from "react";
import { onMount } from "@krate/runtime";

export const Where = createContext("nowhere");

export function Update() {
  const [n, setN] = useState(0);
  if (n === 2) throw new Error("update failed");
  return <button id="update" onClick={() => setN(n + 1)}>{n}</button>;
}

export function Effect() {
  const [on, setOn] = useState(false);
  useEffect(() => {
    if (on) throw new Error("effect failed");
  }, [on]);
  return <button id="effect" onClick={() => setOn(true)}>effect</button>;
}

function Late() {
  onMount(() => {
    throw "mount failed";
  });
  return <i>late</i>;
}

export function Mount() {
  const [on, setOn] = useState(false);
  return <p><button id="mount" onClick={() => setOn(true)}>mount</button>{on && <Late />}</p>;
}

function Row({ n }: { n: number }) {
  if (n === 2) throw new Error("row failed");
  return <li>{n}</li>;
}

export function Rows() {
  const [n, setN] = useState(1);
  return (
    <div>
      <button id="rows" onClick={() => setN(n + 1)}>rows</button>
      <ul>{Array.from({ length: n }, (_, i) => <Row key={i} n={i + 1} />)}</ul>
    </div>
  );
}

export function Handler() {
  const where = useContext(Where);
  return <button id="handler" title={where} onClick={() => { throw new Error("handler failed"); }}>handler</button>;
}

export function InBrowser() {
  if (typeof window !== "undefined" && !(window as any).renderWorks) throw new Error("render failed");
  return <b id="fixed">rendered</b>;
}
