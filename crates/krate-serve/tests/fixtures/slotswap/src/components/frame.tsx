import { ShellFrame } from "./shell-frame";
export async function Frame({ children }: { children: any }) {
  await Promise.resolve();
  return <ShellFrame>{children}</ShellFrame>;
}
