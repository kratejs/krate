"use client";
import { useState } from "react";
import { Button, confirm, toast } from "@krate/components";
import { resetCustomers } from "../actions/customers";

export default function ResetData() {
  const [busy, setBusy] = useState(false);

  async function reset() {
    const sure = await confirm({
      title: "Replace all customers?",
      description: "Every customer you added or changed is lost. This cannot be undone.",
      confirmLabel: "Replace",
      destructive: true,
    });
    if (!sure) return;
    setBusy(true);
    await toast
      .promise(resetCustomers(), {
        loading: "Replacing",
        success: "The sample customers are back",
        error: "Could not replace the customers",
      })
      .catch(() => {}); // the toast says it
    setBusy(false);
  }

  return (
    <Button variant="outline" loading={busy} onClick={reset}>
      Restore the sample data
    </Button>
  );
}
