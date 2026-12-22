import { Tally } from '../components/tally';
// Its Krate island is in the slot of the layout's provider, which a swap to
// a page without Krate islands keeps.
export default async function Page() {
  await Promise.resolve();
  return <main><Tally /></main>;
}
