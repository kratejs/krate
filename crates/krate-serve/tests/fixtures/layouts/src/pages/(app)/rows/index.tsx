import { Count, Radix } from '../../../components/rows';

export const metadata = { title: 'Rows' };
export default async function Rows() {
  return (
    <>
      <h1>Rows</h1>
      <table id="rows"><tbody><Count id="count"><td>x</td></Count><Radix id="radix" /></tbody></table>
    </>
  );
}
