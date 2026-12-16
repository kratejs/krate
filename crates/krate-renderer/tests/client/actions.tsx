import { useActionState, useOptimistic } from "react";
import { useFormStatus } from "react-dom";

function Submit() {
  const { pending } = useFormStatus();
  return <button disabled={pending}>{pending ? "saving" : "save"}</button>;
}

export default function Page() {
  const [state, action, isPending] = useActionState(async (prev: number, data: FormData) => prev + Number(data.get("n")), 0);
  const [shown, add] = useOptimistic(state, (s: number, d: number) => s + d);
  return (
    <form action={action}>
      <input name="n" defaultValue="1" />
      <Submit />
      <p>{shown} {isPending ? "pending" : ""}</p>
      <button type="button" onClick={() => add(1)}>bump</button>
    </form>
  );
}
