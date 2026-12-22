import { Alert, Button, Input, Table } from "@krate/components";
import DeleteCustomer from "../../../components/DeleteCustomer";
import StatusBadge from "../../../components/StatusBadge";
import { revenue, type SortKey } from "../../../lib/customer";
import { customersUrl, readQuery } from "../../../lib/customer-query";
import { findCustomers, getCustomer, PAGE_SIZE } from "../../../lib/customers";
import { capitalize, formatDate, formatMoney } from "../../../lib/format";
import { requireUser } from "../../../lib/session";

export const metadata = { title: "Customers - __PROJECT_DISPLAY_NAME__", description: "Find, add and change customers." };
export const dynamic = "force-dynamic";

const COLUMNS: { key: SortKey; label: string; className?: string }[] = [
  { key: "name", label: "Name" },
  { key: "plan", label: "Plan", className: "wide-only" },
  { key: "status", label: "Status" },
  { key: "revenue", label: "Revenue", className: "number wide-only" },
  { key: "created", label: "Joined", className: "wide-only" },
];

export default async function Customers({ searchParams }: { searchParams: any }) {
  await requireUser();
  const params = await searchParams;
  const asked = readQuery(params);
  const found = await findCustomers(asked);
  const { total } = found;
  const pages = Math.max(1, Math.ceil(total / PAGE_SIZE));
  // The last page can be gone after a delete.
  const query = { ...asked, page: Math.min(asked.page, pages) };
  const { customers } = query.page === asked.page ? found : await findCustomers(query);
  const saved = typeof params.saved === "string" ? await getCustomer(params.saved) : undefined;
  const first = (query.page - 1) * PAGE_SIZE;

  return (
    <>
      <div className="page-head">
        <h1>Customers</h1>
        <Link className="button-link" href="/dashboard/customers/new">Add customer</Link>
      </div>

      {saved ? <Alert variant="success">{saved.name} was saved.</Alert> : null}

      <form className="search" role="search" method="get" action="/dashboard/customers">
        <Input type="search" name="q" defaultValue={query.q} placeholder="Name or email" aria-label="Search customers" />
        {query.sort === "created" && query.dir === "desc" ? null : (
          <>
            <input type="hidden" name="sort" value={query.sort} />
            <input type="hidden" name="dir" value={query.dir} />
          </>
        )}
        <Button type="submit" variant="outline">Search</Button>
      </form>

      {total === 0 ? (
        <div className="panel message">
          <h2>{query.q ? `Nothing matches "${query.q}"` : "No customers yet"}</h2>
          <p className="muted">{query.q ? "Try a shorter word, or part of the email address." : "Add the first one, or put the samples back in Settings."}</p>
          {query.q ? (
            <Link className="button-link" href={customersUrl(query, { q: "", page: 1 })}>Show all customers</Link>
          ) : (
            <Link className="button-link" href="/dashboard/customers/new">Add customer</Link>
          )}
        </div>
      ) : (
        <>
          <Table>
            <Table.Header>
              <Table.Row>
                {COLUMNS.map(({ key, label, className }) => {
                  const active = query.sort === key;
                  const next = active && query.dir === "asc" ? "desc" : "asc";
                  return (
                    <th
                      key={key}
                      scope="col"
                      className={`krate-table-head ${className ?? ""}`}
                      style={key === "revenue" ? { textAlign: "end" } : undefined}
                      aria-sort={active ? (query.dir === "asc" ? "ascending" : "descending") : "none"}
                    >
                      <Link className="sort" href={customersUrl(query, { sort: key, dir: next, page: 1 })}>
                        {label}
                        {active ? <span aria-hidden="true">{query.dir === "asc" ? "\u2191" : "\u2193"}</span> : null}
                      </Link>
                    </th>
                  );
                })}
                <th scope="col" className="krate-table-head">
                  <span className="sr-only">Actions</span>
                </th>
              </Table.Row>
            </Table.Header>
            <Table.Body>
              {customers.map((customer) => (
                <Table.Row key={customer.id}>
                  <Table.Cell>
                    <Link className="customer" href={`/dashboard/customers/${customer.id}`}>{customer.name}</Link>
                    <span className="muted customer-email">{customer.email}</span>
                  </Table.Cell>
                  <Table.Cell class="wide-only">{capitalize(customer.plan)}</Table.Cell>
                  <Table.Cell><StatusBadge status={customer.status} /></Table.Cell>
                  <Table.Cell class="number wide-only">{formatMoney(revenue(customer))}</Table.Cell>
                  <Table.Cell class="wide-only">{formatDate(customer.createdAt)}</Table.Cell>
                  <Table.Cell class="row-actions">
                    <DeleteCustomer id={customer.id} name={customer.name} />
                  </Table.Cell>
                </Table.Row>
              ))}
            </Table.Body>
          </Table>
          <nav className="pager" aria-label="Pages">
            <p className="muted">{first + 1} to {first + customers.length} of {total}</p>
            {query.page > 1 ? <Link rel="prev" href={customersUrl(query, { page: query.page - 1 })}>Previous</Link> : <span aria-hidden="true">Previous</span>}
            {query.page < pages ? <Link rel="next" href={customersUrl(query, { page: query.page + 1 })}>Next</Link> : <span aria-hidden="true">Next</span>}
          </nav>
        </>
      )}
    </>
  );
}
