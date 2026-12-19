import { cookies } from "@krate/runtime/server";
import { BotWorkspaceProvider } from "./ws-context";
export async function Workspace({ children }: { children: any }) {
  const v = (await cookies()).get("v")?.value ?? "0";
  return <BotWorkspaceProvider value={"ws-test@" + v}>{children}</BotWorkspaceProvider>;
}
