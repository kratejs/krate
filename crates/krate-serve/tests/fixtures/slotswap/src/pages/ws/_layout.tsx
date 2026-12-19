import { Providers } from "../../components/providers";
import { Frame } from "../../components/frame";
export default async function Layout({ children }: { children: any }) {
  await Promise.resolve();
  return <Providers><Frame>{children}</Frame></Providers>;
}
