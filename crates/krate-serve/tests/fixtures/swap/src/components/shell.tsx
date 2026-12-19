import { Filters } from "./filters";
export async function Shell({ q }: { q?: string }) {
  await Promise.resolve();
  return <div class="shell"><main><p id="server-q">{q ?? ""}</p><section><Filters /></section><ul>{(q ? [q] : ["a", "b"]).map((x) => <li>{x}</li>)}</ul></main></div>;
}
