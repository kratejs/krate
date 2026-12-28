import { Effect, Handler, Mount, Rows, Update } from "../../components/parts";

export default function Shop() {
  return (
    <main id="content">
      <Update />
      <Effect />
      <Mount />
      <Rows />
      <Handler />
    </main>
  );
}
