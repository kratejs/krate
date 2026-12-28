import { ModuleDetail } from "../../../../components/module-detail";
export default async function Detail() {
  await Promise.resolve();
  return <><nav><a id="to-list" data-krate-link href="/ws/bot/m/">all modules</a></nav><section><header>Module detail</header><ModuleDetail name="base" /></section></>;
}
