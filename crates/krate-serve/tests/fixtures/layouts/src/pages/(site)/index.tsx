import { Bump } from '../../components/bump';
import { Support } from '../../components/support';

export const metadata = { title: 'Home' };
export default async function Home() {
  return <><h1>Home</h1><Bump /><Support /></>;
}
