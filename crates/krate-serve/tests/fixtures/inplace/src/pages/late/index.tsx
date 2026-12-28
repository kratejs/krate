import { Badge } from '../../components/badge';
import { Late } from '../../components/late';
const lead = 'This paragraph is the largest text on the page, so the browser reports it as the largest contentful paint. The component around it waits for a lazy part.';
async function Kids() { await Promise.resolve(); return <><p id="lead">{lead}</p><div id="deep"><Badge id="badge" /></div></>; }
async function Side() { await Promise.resolve(); return <Badge id="side" />; }
export default async function Page() {
  await Promise.resolve();
  return <Late side={<Side />}><Kids /></Late>;
}
