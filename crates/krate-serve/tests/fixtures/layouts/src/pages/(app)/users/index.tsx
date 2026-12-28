import { Body, Row, Table } from '../../../components/table';
import { Some } from '../../../components/rows';

const users = ['ada', 'bo', 'brit', 'cy'];

export const metadata = { title: 'Users' };
export default async function Users({ searchParams }: any) {
  const q = (await searchParams).q ?? '';
  const found = users.filter((u) => u.startsWith(q));
  return (
    <>
      <h1>Users</h1>
      <a id="find-b" href="/users?q=b">b</a><a id="find-z" href="/users?q=z">z</a><a id="find-all" href="/users">all</a>
      <Table id="plain"><Body>{found.map((u) => <Row key={u}><td>{u}</td></Row>)}</Body></Table>
      <table id="live"><Some>{found.map((u) => <tr key={u}><td>{u}</td></tr>)}</Some></table>
    </>
  );
}
