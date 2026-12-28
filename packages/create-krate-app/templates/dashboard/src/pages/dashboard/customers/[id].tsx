import { notFound } from "@krate/runtime/server";
import CustomerForm from "../../../components/CustomerForm";
import DeleteCustomer from "../../../components/DeleteCustomer";
import { getCustomer } from "../../../lib/customers";
import { formatDate } from "../../../lib/format";
import { requireUser } from "../../../lib/session";

export const metadata = { title: "Edit customer - __PROJECT_DISPLAY_NAME__", description: "Change a customer." };
export const dynamic = "force-dynamic";

export default async function EditCustomer({ params }: { params: any }) {
  await requireUser();
  const { id } = await params;
  const customer = await getCustomer(id);
  if (!customer) return notFound();

  return (
    <>
      <div className="page-head">
        <h1>{customer.name}</h1>
        <DeleteCustomer id={customer.id} name={customer.name} leaveTo="/dashboard/customers" />
      </div>
      <p className="muted">Customer since {formatDate(customer.createdAt)}</p>
      <div className="panel form-panel"><CustomerForm customer={customer} submitLabel="Save changes" /></div>
    </>
  );
}
