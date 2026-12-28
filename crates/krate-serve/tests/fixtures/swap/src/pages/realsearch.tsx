import { RealFilters } from "../components/real-filters";
export default async function Search({ searchParams }: any) {
  const { q } = await searchParams;
  return <main><p id="server-q">{q ?? ""}</p><section><RealFilters /></section><ul><li>{q || "all"}</li></ul></main>;
}
