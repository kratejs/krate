import { Widget } from "../../components/widget";

export const dynamic = "force-dynamic";

export default async function Server() {
  return <main id="content"><p>from the server</p><Widget /></main>;
}
