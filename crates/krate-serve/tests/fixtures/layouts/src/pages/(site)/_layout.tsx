export default async function Site({ children }: any) {
  return <div id="site"><a id="to-rows" href="/rows">Rows</a><main>{children}</main></div>;
}
