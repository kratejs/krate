import { Providers } from '../components/providers';
export default async function Layout({ children }: { children: any }) {
  await Promise.resolve();
  return <div id="shell"><Providers>{children}</Providers></div>;
}
