// A server-rendered page: the "use client" scroller runs as a Preact island.
import IslandScroller from '../components/island-scroller';

export default async function Page() {
  const title = await Promise.resolve('scroll island');
  return (
    <main>
      <h1 id="title">{title}</h1>
      <a href="#s3" id="hash-link">s3</a>
      <IslandScroller />
    </main>
  );
}
