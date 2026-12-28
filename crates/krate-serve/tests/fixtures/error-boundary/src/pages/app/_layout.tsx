import { headers } from "@krate/runtime/server";

export default async function AppLayout({ children }: any) {
  const user = (await headers()).get("x-user") ?? "nobody";
  return <section id="app"><h1>Hello {user}</h1>{children}<p id="after">below</p></section>;
}
