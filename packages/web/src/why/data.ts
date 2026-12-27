import run from "../data/why.json";

// The published page-load run (packages/benchmark, `pageload.mjs`), cut down
// to what this page shows by scripts/sync-benchmarks.mjs: the public page of
// each app served by Next.js and by the Krate migration, loaded in Chromium
// with the network throttled to each visitor city's round trip.

export type Result = { fcpMs: number; lcpMs: number; fullyLoadedMs: number; blockingMs: number };
export type Target = "next" | "krate";

export const meta = run.meta;
export const server = run.server;
export const cities = run.cities;
export const migrated = run.sites;

export function result(siteId: string, target: Target, profileId: string): Result {
  const site = migrated.find((s) => s.id === siteId)!;
  return (site[target].times as Record<string, Result>)[profileId];
}

export function bytes(siteId: string, target: Target) {
  return migrated.find((s) => s.id === siteId)![target].bytes;
}

// Written out because the build does not run toLocaleString(), and the figures
// belong in the HTML.
export const whole = (n: number) => String(Math.round(n)).replace(/\B(?=(\d{3})+$)/g, ",");
export const kilobytes = (n: number) => whole(n / 1024) + " KB";

export function median(values: number[]) {
  const v = values.slice().sort((a, b) => a - b);
  const mid = v.length >> 1;
  return v.length % 2 ? v[mid] : (v[mid - 1] + v[mid]) / 2;
}
