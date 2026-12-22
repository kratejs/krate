export default function InnerError({ error }: any) {
  if (error.message === "update failed") throw new Error("the inner page failed too");
  return <div id="inner-error">{error.message}</div>;
}
