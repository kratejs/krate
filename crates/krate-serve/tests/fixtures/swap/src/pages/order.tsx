import { ShareButton } from "../components/share-button";
export default async function Order({ searchParams }: any) {
  await searchParams;
  return <main><h1>Order</h1><p id="stamp">{String(Date.now() + Math.random())}</p><div class="bar"><ShareButton orderId={1} /></div><a id="to-other" data-krate-link href="/other/">other</a></main>;
}
