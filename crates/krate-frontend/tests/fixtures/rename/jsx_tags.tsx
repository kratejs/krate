import { Item } from './item';
const ns = { Tag: (p: any) => p };
export function List(Item: any, ns: any) {
  return (
    <div>
      <Item />
      <ns.Tag>x</ns.Tag>
      <my-el />
    </div>
  );
}
