import { Workspace } from "../../../components/workspace";
export default async function BotLayout({ children }: { children: any }) {
  await Promise.resolve();
  return <Workspace>{children}</Workspace>;
}
