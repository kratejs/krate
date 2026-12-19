"use client";
import { useState } from "react";
import { createPortal } from "react-dom";
import { Canvas, Rect } from "fake-canvas";
import { createShare, revokeShare, touchOrder } from "../actions/share";
export function RealShare({ orderId }: { orderId: number }) {
  const [open, setOpen] = useState(false);
  const [link, setLink] = useState<string | null>(null);
  const [note, setNote] = useState("");
  return (
    <div className="share">
      <Canvas id="cv" width={4} height={4}><Rect x={0} y={0} w={1} h={1} fill="red" /></Canvas>
      <button id="share" onClick={async () => { setLink(await createShare(orderId)); setOpen(true); }}>Share</button>
      <output id="note">{note}</output>
      {open ? createPortal(
        <div role="dialog">
          <p id="share-url">{link}</p>
          <button id="revoke" onClick={async () => { await revokeShare(orderId); setLink(null); setNote("Link revoked"); setOpen(false); }}>Revoke</button>
          <button id="touch" onClick={async () => { await touchOrder(orderId); setNote("Touched"); setOpen(false); }}>Touch</button>
        </div>, document.body) : null}
    </div>
  );
}
