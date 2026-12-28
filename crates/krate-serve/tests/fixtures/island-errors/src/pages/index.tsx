import { useState } from "react";
import { Effect, Label, Safe, Start, Update } from "kit";
import { Effect as EffectR, Label as LabelR, Safe as SafeR, Start as StartR, Update as UpdateR } from "kit-react";
import { Around } from "../components/around";

function text(n: number) {
  if (n === 2) throw new Error("no text for 2");
  return "text " + n;
}

export default function Page() {
  const [n, setN] = useState(0);
  return (
    <main>
      <button id="count" onClick={() => setN(n + 1)}>{n}</button>
      <Around>
        <div id="in-update"><Update id="update" /></div>
        <div id="in-update-react"><UpdateR id="update-react" /></div>
      </Around>
      <div id="in-effect"><Effect id="effect" /></div>
      <div id="in-effect-react"><EffectR id="effect-react" /></div>
      <div id="in-start"><Start id="start" /></div>
      <div id="in-start-react"><StartR id="start-react" /></div>
      <div id="in-safe"><Safe id="safe" /></div>
      <div id="in-safe-react"><SafeR id="safe-react" /></div>
      <div id="in-label"><Label id="label" text={text(n)} /></div>
      <div id="in-label-react"><LabelR id="label-react" text={text(n)} /></div>
    </main>
  );
}
