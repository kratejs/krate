// What a customer is, shared by the server and the browser.

export const PLANS = { starter: 9, team: 19, business: 39 } as const;
export const STATUSES = ["active", "trial", "canceled"] as const;
export const MAX_SEATS = 500;

export type Plan = keyof typeof PLANS;
export type Status = (typeof STATUSES)[number];

export interface CustomerInput {
  name: string;
  email: string;
  plan: Plan;
  status: Status;
  seats: number;
  notes: string;
}

export interface Customer extends CustomerInput {
  id: string;
  /** ISO time. */
  createdAt: string;
}

export type SortKey = "name" | "plan" | "status" | "revenue" | "created";

export interface CustomerQuery {
  q: string;
  sort: SortKey;
  dir: "asc" | "desc";
  page: number;
}

/** What a customer pays each month, in dollars. */
export function revenue(customer: Pick<Customer, "plan" | "seats" | "status">): number {
  return customer.status === "active" ? PLANS[customer.plan] * customer.seats : 0;
}

/** What was typed in the form, as text, with a message for each wrong field. */
export interface CustomerFormState {
  values: Record<string, string>;
  errors: Record<string, string>;
}

const FIELDS = ["name", "email", "plan", "status", "seats", "notes"];

/** Reads and checks the form. The browser checks too, but it can be bypassed. */
export function parseCustomer(form: FormData): CustomerFormState & { input: CustomerInput } {
  const values = Object.fromEntries(FIELDS.map((name) => [name, String(form.get(name) ?? "").trim()]));
  const errors: Record<string, string> = {};
  const seats = Number(values.seats);

  if (!values.name) errors.name = "Enter a name.";
  else if (values.name.length > 80) errors.name = "Use 80 characters or fewer.";
  if (!/^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(values.email)) errors.email = "Enter an email address, such as name@example.com.";
  if (!Object.hasOwn(PLANS, values.plan)) errors.plan = "Choose a plan.";
  if (!(STATUSES as readonly string[]).includes(values.status)) errors.status = "Choose a status.";
  if (!Number.isInteger(seats) || seats < 1 || seats > MAX_SEATS) errors.seats = `Enter a whole number from 1 to ${MAX_SEATS}.`;
  if (values.notes.length > 500) errors.notes = "Use 500 characters or fewer.";

  const input = { ...values, seats, email: values.email.toLowerCase() } as unknown as CustomerInput;
  return { values, errors, input };
}
