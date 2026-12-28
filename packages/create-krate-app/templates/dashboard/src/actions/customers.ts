"use server";
import { revalidatePath } from "@krate/runtime/cache";
import { redirect } from "@krate/runtime/server";
import { parseCustomer, type CustomerFormState } from "../lib/customer";
import * as store from "../lib/customers";
import { requireUser } from "../lib/session";

/** Creates or updates a customer, or returns what is wrong with the form. */
export async function saveCustomer(_previous: CustomerFormState | null, form: FormData): Promise<CustomerFormState | null> {
  await requireUser();
  const id = String(form.get("id") ?? "");
  const { values, errors, input } = parseCustomer(form);
  if (!errors.email && (await store.emailTaken(input.email, id || undefined))) errors.email = "Another customer has this email address.";
  if (Object.keys(errors).length > 0) return { values, errors };

  if (id) await store.updateCustomer(id, input);
  const saved = id || (await store.createCustomer(input));
  return redirect(`/dashboard/customers?saved=${encodeURIComponent(saved)}`);
}

export async function deleteCustomer(id: string): Promise<void> {
  await requireUser();
  await store.deleteCustomer(String(id));
  revalidatePath("/dashboard/customers");
}

export async function restoreCustomer(id: string): Promise<void> {
  await requireUser();
  await store.restoreCustomer(String(id));
  revalidatePath("/dashboard/customers");
}

export async function resetCustomers(): Promise<void> {
  await requireUser();
  await store.resetCustomers();
  revalidatePath("/dashboard");
}
