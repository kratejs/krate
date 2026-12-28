import { Filters } from "../components/filters";
export default async function Search({ searchParams }: any) {
  const { q } = await searchParams;
  return <main><p id="server-q">{q ?? ""}</p><section><Filters /></section><ul><li>{q || "all"}</li></ul></main>;
}
