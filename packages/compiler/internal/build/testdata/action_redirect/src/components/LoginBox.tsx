"use client";
import { useActionState } from "react";
import { login } from "../actions/nav";

// Reads state.error without a guard: a redirect must not render a null state.
export default function LoginBox() {
  const [state, formAction] = useActionState(login, { error: "" });
  return (
    <form action={formAction}>
      <input id="client-user" name="user" />
      <button id="client-login" type="submit">login</button>
      <p id="client-error">{state.error}</p>
    </form>
  );
}
