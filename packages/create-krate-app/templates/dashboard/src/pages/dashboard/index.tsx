import { LinkButton } from "@krate/components";
import RevenueChart from "../../components/RevenueChart";
import StatusBadge from "../../components/StatusBadge";
import { revenue } from "../../lib/customer";
import { allCustomers } from "../../lib/customers";
import { formatDate, formatMoney } from "../../lib/format";
import { requireUser } from "../../lib/session";
import { joinedSince, revenueByMonth } from "../../lib/stats";

export const metadata = { title: "Overview - __PROJECT_DISPLAY_NAME__", description: "Revenue and customers at a glance." };
export const dynamic = "force-dynamic";

export default async function Overview() {
  await requireUser();
  const customers = await allCustomers();
  const now = new Date();
  const months = revenueByMonth(customers, now);
  const [before, current] = months.slice(-2).map((month) => month.revenue);
  const growth = before > 0 ? (current - before) / before : 0;
  const count = (status: string) => customers.filter((customer) => customer.status === status).length;
  const newest = [...customers].sort((a, b) => b.createdAt.localeCompare(a.createdAt)).slice(0, 5);

  const stats = [
    { label: "Monthly revenue", value: formatMoney(current), note: Math.abs(growth) < 0.001 ? "The same as last month" : `${growth < 0 ? "Down" : "Up"} ${Math.abs(growth * 100).toFixed(1)}% on last month` },
    { label: "Paying customers", value: count("active"), note: `${formatMoney(customers.reduce((sum, c) => sum + revenue(c), 0) / Math.max(count("active"), 1))} each on average` },
    { label: "On trial", value: count("trial"), note: `${customers.length} customers in all` },
    { label: "New customers", value: joinedSince(customers, 30, now), note: "In the last 30 days" },
  ];

  return (
    <>
      <div className="page-head">
        <h1>Overview</h1>
        <LinkButton href="/dashboard/customers/new">Add customer</LinkButton>
      </div>

      <dl className="stats">
        {stats.map((stat) => (
          <div key={stat.label} className="panel stat">
            <dt>{stat.label}</dt>
            <dd className="stat-value">{stat.value}</dd>
            <dd className="muted">{stat.note}</dd>
          </div>
        ))}
      </dl>

      <div className="columns">
        <section className="panel" aria-labelledby="revenue-title">
          <h2 id="revenue-title">Monthly revenue</h2>
          <p className="muted">At the end of each month</p>
          <RevenueChart months={months} />
        </section>

        <section className="panel" aria-labelledby="newest-title">
          <h2 id="newest-title">Newest customers</h2>
          {newest.length === 0 ? (
            <p className="muted">Nobody yet. Customers you add appear here.</p>
          ) : (
            <ul className="newest">
              {newest.map((customer) => (
                <li key={customer.id}>
                  <div>
                    <Link href={`/dashboard/customers/${customer.id}`}>{customer.name}</Link>
                    <span className="muted">Joined {formatDate(customer.createdAt)}</span>
                  </div>
                  <StatusBadge status={customer.status} />
                </li>
              ))}
            </ul>
          )}
        </section>
      </div>
    </>
  );
}
