"use client";
import { useState } from "react";
import { Dialog } from "radix-ui";
import { createShare, revokeShare, touchOrder } from "../actions/share";
export function ShareButton({ orderId }: { orderId: number }) {
  const [open, setOpen] = useState(false);
  const [link, setLink] = useState<string | null>(null);
  const [note, setNote] = useState("");
  return (
    <div className="share">
      <button id="share" onClick={async () => { setLink(await createShare(orderId)); setOpen(true); }}>Share</button>
      <output id="note">{note}</output>
      <Dialog.Root open={open} onOpenChange={setOpen}>
        <Dialog.Portal>
          <Dialog.Content aria-describedby={undefined}>
            <Dialog.Title>Share link</Dialog.Title>
            <p id="share-url">{link}</p>
            <button id="revoke" onClick={async () => { await revokeShare(orderId); setLink(null); setNote("Link revoked"); setOpen(false); }}>Revoke</button>
            <button id="touch" onClick={async () => { await touchOrder(orderId); setNote("Touched"); setOpen(false); }}>Touch</button>
          </Dialog.Content>
        </Dialog.Portal>
      </Dialog.Root>
    </div>
  );
}
