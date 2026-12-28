import CustomerForm from "../../../components/CustomerForm";
import { requireUser } from "../../../lib/session";

export const metadata = { title: "Add customer - __PROJECT_DISPLAY_NAME__", description: "Add a customer." };
export const dynamic = "force-dynamic";

export default async function NewCustomer() {
  await requireUser();

  return (
    <>
      <div className="page-head">
        <h1>Add customer</h1>
      </div>
      <div className="panel form-panel"><CustomerForm submitLabel="Add customer" /></div>
    </>
  );
}
