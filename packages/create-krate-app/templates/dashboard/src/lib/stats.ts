import { revenue, type Customer } from "./customer";

export interface Month {
  /** "Mar" */
  label: string;
  /** "March 2026" */
  name: string;
  revenue: number;
}

const short = new Intl.DateTimeFormat("en-US", { month: "short", timeZone: "UTC" });
const long = new Intl.DateTimeFormat("en-US", { month: "long", year: "numeric", timeZone: "UTC" });

/** The monthly revenue at the end of each of the last 12 months, from who had joined by then. */
export function revenueByMonth(customers: Customer[], now: Date): Month[] {
  return Array.from({ length: 12 }, (_, i) => {
    const start = new Date(Date.UTC(now.getUTCFullYear(), now.getUTCMonth() - 11 + i, 1));
    const end = new Date(Date.UTC(start.getUTCFullYear(), start.getUTCMonth() + 1, 1)).toISOString();
    const joined = customers.filter((customer) => customer.createdAt < end);
    return { label: short.format(start), name: long.format(start), revenue: joined.reduce((sum, c) => sum + revenue(c), 0) };
  });
}

export function joinedSince(customers: Customer[], days: number, now: Date): number {
  const since = new Date(now.getTime() - days * 24 * 60 * 60 * 1000).toISOString();
  return customers.filter((customer) => customer.createdAt >= since).length;
}

/** Round values for an axis from 0 to at least `max`, in a handful of steps. */
export function axisTicks(max: number): number[] {
  const rough = Math.max(max, 1) / 4;
  const power = 10 ** Math.floor(Math.log10(rough));
  const step = [1, 2, 2.5, 5, 10].map((n) => n * power).find((n) => n >= rough) ?? rough;
  return Array.from({ length: Math.ceil(Math.max(max, 1) / step) + 1 }, (_, i) => i * step);
}
