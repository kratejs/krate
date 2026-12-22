export default function CustomerNotFound() {
  return (
    <div className="message">
      <Head>
        <title>Customer not found</title>
      </Head>
      <h1>Customer not found</h1>
      <p className="muted">It may have been deleted.</p>
      <Link className="button-link" href="/dashboard/customers">All customers</Link>
    </div>
  );
}
