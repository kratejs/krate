import { createMemo, createSignal } from "@krate/runtime";

const finishes = ["Chalk", "Carbon", "Sage"];
const switches = [
  { name: "Linear", feel: "Smooth", price: 145 },
  { name: "Tactile", feel: "Light bump", price: 155 },
  { name: "Silent", feel: "Quiet", price: 165 },
];
type Order = { id: number; finish: string; kind: number; packed: boolean };

export function Studio() {
  const [finish, setFinish] = createSignal("Chalk");
  const [kind, setKind] = createSignal(0);
  const [orders, setOrders] = createSignal<Order[]>([
    { id: 814, finish: "Sage", kind: 1, packed: false },
    { id: 813, finish: "Carbon", kind: 2, packed: false },
    { id: 812, finish: "Chalk", kind: 0, packed: true },
  ]);
  const [packed, setPacked] = createSignal(false);
  const [active, setActive] = createSignal(814);
  const [added, setAdded] = createSignal(0);
  const [notice, setNotice] = createSignal("");
  const queue = createMemo(() => orders().filter((o) => o.packed === packed()));
  const selected = createMemo(() => queue().find((o) => o.id === active()) ?? queue()[0]);

  const place = () => {
    const id = orders()[0].id + 1;
    setOrders([{ id, finish: finish(), kind: kind(), packed: false }, ...orders()]);
    setPacked(false);
    setActive(id);
    setAdded(id);
    setNotice("");
    document.getElementById("queue")?.scrollTo(0, 0);
  };
  const toggle = () => {
    const order = selected();
    if (!order) return;
    setOrders(orders().map((o) => (o.id === order.id ? { ...o, packed: !o.packed } : o)));
    setNotice("Order #" + order.id + (order.packed ? " reopened." : " packed."));
    if (!queue().length) document.getElementById("history")?.focus({ preventScroll: true });
  };
  const download = () => {
    const order = selected();
    if (!order) return;
    const slip = `Studio Orders\nPacking slip #${order.id}\n\n1 × Studio 65\nFinish: ${order.finish}\nSwitches: ${switches[order.kind].name}\n`;
    const link = document.createElement("a");
    link.download = "studio-" + order.id + ".txt";
    link.href = URL.createObjectURL(new Blob([slip], { type: "text/plain" }));
    link.click();
    setTimeout(() => URL.revokeObjectURL(link.href), 30000);
    setNotice("Packing slip #" + order.id + " prepared.");
  };

  return (
    <>
      <div class="product">
        <div class="studio">
          <img id="board" alt="" width="658" height="244" src={"/studio65.svg#" + finish()} />
        </div>
        <div class="config">
          <div class="line">
            <h2>Studio 65</h2>
            <b id="price" aria-live="polite">
              £{switches[kind()].price}
            </b>
          </div>
          <div class="line">
            <span>Finish</span>
            <strong>{finish()}</strong>
          </div>
          <div class="swatches" role="group" aria-label="Keyboard finish">
            {finishes.map((name) => (
              <button
                aria-label={name}
                aria-pressed={finish() === name}
                onClick={() => {
                  setFinish(name);
                  setAdded(0);
                }}
              />
            ))}
          </div>
          <div class="line">
            <span>Switches</span>
            <strong>{switches[kind()].feel}</strong>
          </div>
          <div class="switches" role="group" aria-label="Key switches">
            {switches.map((item, i) => (
              <button
                aria-pressed={kind() === i}
                onClick={() => {
                  setKind(i);
                  setAdded(0);
                }}
              >
                {item.name}
              </button>
            ))}
          </div>
          <button class="submit" onClick={place}>
            Place demo order →
          </button>
          <output id="added">
            <a class="link" hidden={!added()} href="#desktop">
              View order #{added()} at the packing desk
            </a>
          </output>
          <noscript>Enable JavaScript to configure a keyboard and try the packing desk.</noscript>
        </div>
      </div>
      <div class="caption">
        Try changing the finish or switches, then send an order to the desktop app below.
      </div>
      <details class="explanation">
        <summary>How it works</summary>
        <p>
          The product arrives as HTML. Signals update the finish and price as you make a selection. A real
          store could save the order with a server action. This demo keeps orders in this page until you
          reload.
        </p>
        <a class="link" href="/docs/core-concepts/reactivity/">
          How updates work →
        </a>
      </details>
      <section class="native" id="desktop" tabindex={-1}>
        <div>
          <h2>A desktop app for your shop.</h2>
          <p>
            Reuse your web components in a Mac, Windows or Linux app with Krate Native. Connect them to local
            files, desktop menus and notifications.
          </p>
          <p>
            Try the browser demo. Select an order to check its configuration, export a packing slip or mark it
            as packed.
          </p>
          <a class="link" href="/docs/native/getting-started/">
            Try Krate Native →
          </a>
          <p class="fine">Native is in Labs and may change.</p>
        </div>
        <div class="app">
          <div class="title">
            <i />
            <i />
            <i />
            <b>Studio Orders</b>
          </div>
          <div class="desk">
            <div class="line">
              <b id="pending" aria-live="polite">
                {queue().length}
                {packed() ? " packed" : " to pack"}
              </b>
              <button
                id="history"
                onClick={() => {
                  setPacked(!packed());
                  setNotice("");
                }}
              >
                {packed() ? "View open" : "View packed"}
              </button>
            </div>
            <div id="queue">
              {queue().map((o) => (
                <button
                  class="entry"
                  key={o.id}
                  aria-pressed={selected()?.id === o.id}
                  onClick={() => {
                    setActive(o.id);
                    setNotice("");
                  }}
                >
                  <img alt="" src={"/studio65.svg#" + o.finish} />
                  <span>
                    <b>Order #{o.id}</b>
                    <small>
                      {o.finish} · {switches[o.kind].name}
                    </small>
                  </span>
                  <span>£{switches[o.kind].price}</span>
                </button>
              ))}
              <span hidden={queue().length > 0}>
                {packed() ? "No packed orders yet." : "All caught up. Try another keyboard above."}
              </span>
            </div>
            <div id="detail" hidden={!selected()}>
              <div id="spec">
                #{selected()?.id} · Studio 65 · {selected()?.finish} · {switches[selected()?.kind ?? 0].name}
              </div>
              <div class="line">
                <button id="slip" onClick={download}>
                  Export slip
                </button>
                <button id="pack" onClick={toggle}>
                  {packed() ? "Reopen" : "Mark packed"}
                </button>
              </div>
            </div>
            <output id="notice">{notice()}</output>
          </div>
        </div>
      </section>
    </>
  );
}
