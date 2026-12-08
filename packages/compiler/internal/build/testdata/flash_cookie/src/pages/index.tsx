import { useActionState } from "react";
import { signIn } from "../actions/auth";

export default function Home() {
  const [state, formAction] = useActionState(signIn, { error: "" });
  return (
    <main>
      <h1 id="page">sign in</h1>
      <form id="f" action={formAction}>
        <input id="name" name="name" defaultValue={state.name} />
        <input id="pass" name="password" type="password" defaultValue={state.pass} />
        <button type="submit">go</button>
        <p id="error">{state.error}</p>
      </form>
    </main>
  );
}
