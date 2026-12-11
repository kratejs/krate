import { useActionState } from "react";
import { goAbsolute } from "../actions/nav";

export default function Absolute() {
  const [state, formAction] = useActionState(goAbsolute, { error: "" });
  return (
    <main>
      <h1 id="page">absolute</h1>
      <form action={formAction}>
        <input id="origin" name="origin" />
        <button id="abs" type="submit">go</button>
        {state.error && <p id="error">{state.error}</p>}
      </form>
    </main>
  );
}
