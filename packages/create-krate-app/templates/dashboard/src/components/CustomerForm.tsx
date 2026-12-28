"use client";
import { useActionState } from "react";
import { Form, LinkButton, NativeSelect, RadioGroup } from "@krate/components";
import { saveCustomer } from "../actions/customers";
import { MAX_SEATS, PLANS, STATUSES, type Customer } from "../lib/customer";
import { capitalize, formatMoney } from "../lib/format";

const plans = Object.entries(PLANS).map(([value, price]) => ({
  value,
  label: `${capitalize(value)} (${formatMoney(price)} per seat)`,
}));

export default function CustomerForm({ customer, submitLabel }: { customer?: Customer; submitLabel: string }) {
  const [state, action, pending] = useActionState(saveCustomer, null);
  const errors = state?.errors ?? {};
  const value = (name: "name" | "email" | "plan" | "status" | "seats" | "notes", first = "") =>
    state?.values[name] ?? String(customer?.[name] ?? first);

  return (
    <Form action={action} method="post">
      <Form.ErrorSummary errors={errors} />
      <input type="hidden" name="id" value={customer?.id ?? ""} />
      <Form.Field label="Name" required error={errors.name}>
        <Form.Input id="name" name="name" defaultValue={value("name")} maxLength={80} autoComplete="off" required />
      </Form.Field>
      <Form.Field label="Email" required error={errors.email}>
        <Form.Input type="email" id="email" name="email" defaultValue={value("email")} autoComplete="off" required />
      </Form.Field>
      <div className="form-row">
        <Form.Field label="Plan" error={errors.plan}>
          <NativeSelect id="plan" name="plan" defaultValue={value("plan", "team")} options={plans} />
        </Form.Field>
        <Form.Field label="Seats" required error={errors.seats}>
          <Form.Input type="number" id="seats" name="seats" defaultValue={value("seats", "5")} min={1} max={MAX_SEATS} required />
        </Form.Field>
      </div>
      <fieldset className="form-group">
        <legend>Status</legend>
        <RadioGroup name="status" defaultValue={value("status", "trial")} label="Status">
          {STATUSES.map((status) => (
            <RadioGroup.Item key={status} value={status}>
              {capitalize(status)}
            </RadioGroup.Item>
          ))}
        </RadioGroup>
        {errors.status ? <p className="form-error">{errors.status}</p> : null}
      </fieldset>
      <Form.Field label="Notes" description="Only your team sees them." error={errors.notes}>
        <Form.Textarea id="notes" name="notes" rows={3} maxLength={500} defaultValue={value("notes")} />
      </Form.Field>
      <div className="actions">
        <Form.Submit loading={pending}>{submitLabel}</Form.Submit>
        <LinkButton variant="ghost" href="/dashboard/customers">Cancel</LinkButton>
      </div>
    </Form>
  );
}
