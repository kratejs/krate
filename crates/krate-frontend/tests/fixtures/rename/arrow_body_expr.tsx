const x = 1;
export const C = ({ x }: { x: number }) => <div data-x={x}>{x}</div>;
export const D = (props: { x: number }) => {
  const { x } = props;
  return <span>{x}</span>;
};
