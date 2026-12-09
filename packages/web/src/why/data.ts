import raw from "../data/migration-pageload.json";

// The published page-load run (packages/benchmark, `pageload.mjs`): the same
// pages of each app served by Next.js and by the Krate migration, loaded in
// Chromium with the network throttled to each visitor city's round trip.

export type Result = {
  fcpMs: number;
  lcpMs: number;
  fullyLoadedMs: number;
  blockingMs: number;
  requests: number;
  bytes: { total: number; html: number; js: number; css: number; image: number; font: number; other: number };
};
export type Target = "next" | "krate";
export type City = { id: string; name: string; country: string; lat: number; lon: number; rttMs: number };
export type Site = {
  id: string;
  name: string;
  kind: string;
  repo: string;
  commit: string | null;
  changes: number | null;
  native: boolean;
  signedIn?: boolean;
};

export const meta = raw.meta as {
  date: string;
  krate: string;
  migratedWith?: string;
  runs: number;
  cpus: number;
  chromium: string;
  loadAverage?: { min: number; max: number; mean: number };
};
export const server = raw.server as { name: string; country: string; lat: number; lon: number };
export const connection = raw.profiles[0] as { downKbps: number; upKbps: number; cpuSlowdown: number };

// The profile every table on the page uses: Lighthouse's mobile preset.
export const STANDARD = "lighthouse-mobile";

export const cities = (raw.profiles as any[]).filter((p) => typeof p.lat === "number") as City[];
export const sites = raw.apps as unknown as Site[];
// The five migrated apps, by their public landing page: without the signed-in
// entries and without the page written natively for each tool.
export const migrated = sites.filter((s) => !s.native && !s.signedIn);

export function result(siteId: string, target: Target, profileId: string): Result {
  const app = (raw.apps as any[]).find((a) => a.id === siteId);
  return app.pages[0].results[target][profileId];
}

export const seconds = (ms: number) => (ms / 1000).toFixed(ms < 995 ? 2 : 1) + "\u00A0s";
export const kilobytes = (n: number) => Math.round(n / 1024).toLocaleString("en-US") + " KB";
export const times = (a: number, b: number) => (a / b >= 10 ? Math.round(a / b).toString() : (a / b).toFixed(1)) + "x";

export function median(values: number[]) {
  const v = values.slice().sort((a, b) => a - b);
  const mid = v.length >> 1;
  return v.length % 2 ? v[mid] : (v[mid - 1] + v[mid]) / 2;
}
