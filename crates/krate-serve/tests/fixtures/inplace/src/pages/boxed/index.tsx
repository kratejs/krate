import { Badge } from '../../components/badge';
import { Box } from '../../components/box';
const lead = 'This paragraph is the largest text on the page, so the browser reports it as the largest contentful paint. It sits inside an element a client component renders.';
async function Kids() { await Promise.resolve(); return <>loose text<Badge id="badge" /><p id="lead">{lead}</p><p id="tail">tail</p></>; }
export default async function Page() {
  await Promise.resolve();
  return <Box><Kids /></Box>;
}
