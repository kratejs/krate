"use client";
import { useState } from "react";
import { useRouter } from "@krate/runtime";
import { Button, confirm, toast } from "@krate/components";
import { deleteCustomer, restoreCustomer } from "../actions/customers";

interface Props {
  id: string;
  name: string;
  /** Where to go afterwards, on a page that shows only this customer. */
  leaveTo?: string;
}

/** Asks, deletes, and offers to undo it. */
export default function DeleteCustomer({ id, name, leaveTo }: Props) {
  const [busy, setBusy] = useState(false);
  const router = useRouter();

  async function undo(customer: { id: string; name: string }) {
    try {
      await restoreCustomer(customer.id);
      toast({ title: `${customer.name} is back`, variant: "success" });
    } catch {
      toast({ title: `Could not restore ${customer.name}`, description: "Try again in a moment.", variant: "destructive" });
    }
  }

  async function remove() {
    // Props are read live, and this row shows the next customer once this one is
    // gone: keep who it was.
    const customer = { id, name };
    const sure = await confirm({
      title: `Delete ${customer.name}?`,
      description: "You can undo this right after.",
      confirmLabel: "Delete",
      destructive: true,
    });
    if (!sure) return;
    setBusy(true);
    try {
      await deleteCustomer(customer.id);
      if (leaveTo) router.push(leaveTo);
      toast({ title: `${customer.name} was deleted`, action: { label: "Undo", onClick: () => undo(customer) } });
    } catch {
      toast({ title: `Could not delete ${customer.name}`, description: "Try again in a moment.", variant: "destructive" });
    } finally {
      setBusy(false);
    }
  }

  return leaveTo ? (
    <Button variant="destructive" loading={busy} onClick={remove}>
      Delete customer
    </Button>
  ) : (
    <Button variant="ghost" size="icon" loading={busy} onClick={remove} aria-label={`Delete ${name}`}>
      <Icon name="lucide:trash-2" width="18" height="18" />
    </Button>
  );
}
