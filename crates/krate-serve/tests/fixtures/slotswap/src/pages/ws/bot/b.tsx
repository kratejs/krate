import { cookies } from "@krate/runtime/server";
import { BrandForm } from "../../../components/brand-form";
import { SaveBar } from "../../../components/save-bar";
export default async function B() {
  const v = (await cookies()).get("v")?.value ?? "0";
  if (v === "2") return <><div class="bar">bar</div><header>Brand page saved</header><SaveBar /></>;
  if (v === "1") return <><div class="bar">bar</div><header>Brand page</header><BrandForm /><SaveBar /><a id="to-a" data-krate-link href="/ws/bot/a/">modules</a></>;
  return <><div class="bar">bar</div><header>Brand page</header><BrandForm /><a id="to-a" data-krate-link href="/ws/bot/a/">modules</a></>;
}
