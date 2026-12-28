import { Badge } from '../components/badge';
import { Counter } from '../components/counter';
const lead = 'This paragraph is the largest text on the page, so the browser reports it as the largest contentful paint. It was rendered on the server and must be painted once.';
export default async function Page() {
  await Promise.resolve();
  return <>
    <header id="top"><b>Fixture</b></header>
    <main id="main"><h1 id="hero">One paint</h1><p id="lead">{lead}</p><Badge id="badge" /><Counter /></main>
    <footer id="foot">footer text</footer>
  </>;
}
