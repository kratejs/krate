import { Providers } from "../components/providers";
import { Shell } from "../components/shell";
export default async function Wrapped({ searchParams }: any) {
  const { q } = await searchParams;
  return <Providers><Shell q={q} /></Providers>;
}
