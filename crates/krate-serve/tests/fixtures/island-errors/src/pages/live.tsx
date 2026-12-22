import { Effect, Safe, Start, Update } from "kit";
import { Effect as EffectR, Safe as SafeR, Start as StartR, Update as UpdateR } from "kit-react";

export const dynamic = "force-dynamic";

export default async function Live() {
  return (
    <main>
      <div id="in-update"><Update id="update" /></div>
      <div id="in-update-react"><UpdateR id="update-react" /></div>
      <div id="in-effect"><Effect id="effect" /></div>
      <div id="in-effect-react"><EffectR id="effect-react" /></div>
      <div id="in-start"><Start id="start" /></div>
      <div id="in-start-react"><StartR id="start-react" /></div>
      <div id="in-safe"><Safe id="safe" /></div>
      <div id="in-safe-react"><SafeR id="safe-react" /></div>
    </main>
  );
}
