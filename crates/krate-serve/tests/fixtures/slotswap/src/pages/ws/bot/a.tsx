import { ModulesList } from "../../../components/modules-list";
export default async function A() {
  await Promise.resolve();
  return <><div class="bar">bar</div><header>Modules page</header><ModulesList /><a id="to-b" data-krate-link href="/ws/bot/b/">brand</a></>;
}
