import type { CustomerQuery, SortKey } from "./customer";

const SORTS: SortKey[] = ["name", "plan", "status", "revenue", "created"];
const DEFAULTS: CustomerQuery = { q: "", sort: "created", dir: "desc", page: 1 };

/** Reads the table's state from the address; anything unknown gets its default. */
export function readQuery(params: Record<string, string | string[] | undefined>): CustomerQuery {
  const one = (name: string) => String([params[name] ?? ""].flat()[0] ?? "").trim();
  const sort = SORTS.find((key) => key === one("sort")) ?? DEFAULTS.sort;
  const dir = one("dir") === "asc" ? "asc" : one("dir") === "desc" ? "desc" : sort === DEFAULTS.sort ? DEFAULTS.dir : "asc";
  return { q: one("q").slice(0, 100), sort, dir, page: Math.max(1, Math.floor(Number(one("page"))) || 1) };
}

/** The address of the table in another state, with the defaults left out. */
export function customersUrl(query: CustomerQuery, change: Partial<CustomerQuery> = {}): string {
  const next = { ...query, ...change };
  const params = new URLSearchParams();
  if (next.q) params.set("q", next.q);
  if (next.sort !== DEFAULTS.sort || next.dir !== DEFAULTS.dir) {
    params.set("sort", next.sort);
    params.set("dir", next.dir);
  }
  if (next.page > 1) params.set("page", String(next.page));
  const search = params.toString();
  return `/dashboard/customers${search ? `?${search}` : ""}`;
}
