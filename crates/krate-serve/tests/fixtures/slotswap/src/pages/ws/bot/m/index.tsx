import { ModuleRows } from "../../../../components/module-rows";
export default async function List() {
  await Promise.resolve();
  return <><header>Module list</header><ModuleRows /><a id="to-detail" data-krate-link href="/ws/bot/m/base/">base</a></>;
}
