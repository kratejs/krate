import benchmarks from "../data/benchmarks.json";
import { migrated, sites, result, median, STANDARD, type Result } from "./data";

// Every figure below is read from a published benchmark run or from a cited
// study, so the page cannot drift from its sources.
export function at(id: string, target: "next" | "krate") {
  return result(id, target, STANDARD);
}
export const finishedSooner = median(migrated.map((s) => at(s.id, "next").fullyLoadedMs / at(s.id, "krate").fullyLoadedMs));
export const paintedSooner = median(migrated.map((s) => at(s.id, "next").lcpMs / at(s.id, "krate").lcpMs));
// Blocking time: how long the page keeps the phone from responding while it loads.
export const calmerBy = median(migrated.map((s) => 1 - at(s.id, "krate").blockingMs / Math.max(1, at(s.id, "next").blockingMs)));
export const lighterBy = median(migrated.map((s) => 1 - at(s.id, "krate").bytes.total / at(s.id, "next").bytes.total));
export const fewestEdits = Math.min(...migrated.map((s) => s.changes ?? 0));
export const mostEdits = Math.max(...migrated.map((s) => s.changes ?? 0));
export const longest = Math.max(...migrated.flatMap((s) => [at(s.id, "next").fullyLoadedMs, at(s.id, "krate").fullyLoadedMs]));

export const KINDS = [
  { key: "html", label: "The page itself" },
  { key: "css", label: "Styling" },
  { key: "js", label: "Code to download and run" },
  { key: "media", label: "Images and fonts" },
  { key: "other", label: "Data fetched in the background" },
] as const;
export function weight(ids: string[], target: "next" | "krate") {
  const avg = (pick: (b: Result["bytes"]) => number) => ids.reduce((sum, id) => sum + pick(at(id, target).bytes), 0) / ids.length;
  return { html: avg((b) => b.html), css: avg((b) => b.css), js: avg((b) => b.js), media: avg((b) => b.image + b.font), other: avg((b) => b.other) };
}
export const native = sites.find((s) => s.native)!;
export const WEIGHTS = [
  { title: "The five migrated sites, on average", next: weight(migrated.map((s) => s.id), "next"), krate: weight(migrated.map((s) => s.id), "krate") },
  { title: "A simple page written for each tool from the start", next: weight([native.id], "next"), krate: weight([native.id], "krate") },
];
export function sum(w: Record<string, number>) {
  return Object.values(w).reduce((a, b) => a + b, 0);
}
export const heaviest = Math.max(...WEIGHTS.flatMap((w) => [sum(w.next), sum(w.krate)]));

// Google/SOASTA, 2017: how much likelier a mobile visitor is to leave,
// compared with a page that loads in one second.
export const BOUNCE = [
  { load: "3 seconds", rise: 32 },
  { load: "5 seconds", rise: 90 },
  { load: "6 seconds", rise: 106 },
  { load: "10 seconds", rise: 123 },
];

export const krateBuild = benchmarks.build.find((r) => r.id === "krate")!;
export const nextBuild = benchmarks.build.find((r) => r.id === "nextjs")!;
// Both sides are one framework server process answering the route: Krate through `krate serve` (Go route on its sidecar) and a single `next start`.
export const goApi = benchmarks.api.find((r) => r.id === "krate-go-serve")!;
export const nextApi = benchmarks.api.find((r) => r.id === "nextjs")!;

export const SOURCES = [
  { who: "Google and SOASTA, 2017", what: "Mobile page speed benchmarks: how the chance of a visitor leaving rises with load time. Modelled from mobile landing-page data; the increases are relative to a one-second load.", url: "https://thinkwithgoogle.com/_qs/documents/57/mobile-page-speed-new-industry-benchmarks.pdf" },
  { who: "Google Ad Manager, 2016", what: "The need for mobile speed: 53% of mobile visits are abandoned when a page takes longer than 3 seconds. Aggregated Google Analytics data from mobile sites.", url: "https://blog.google/products/admanager/the-need-for-mobile-speed/" },
  { who: "Deloitte Digital, 2020", what: "Milliseconds Make Millions: 37 brands and over 30 million sessions. A 0.1 second faster mobile site went with 8.4% more retail conversions and 10.1% more travel conversions. Commissioned by Google.", url: "https://www.deloitte.com/ie/en/services/consulting/research/milliseconds-make-millions.html" },
  { who: "Vodafone, 2021", what: "An A/B test on one landing page: main content appearing 31% sooner led to 8% more sales.", url: "https://web.dev/case-studies/vodafone" },
  { who: "Rakuten 24", what: "A one-month A/B test on one landing page: the faster version earned 53.37% more revenue per visitor and converted 33.13% better.", url: "https://web.dev/case-studies/rakuten" },
  { who: "Google Search Central", what: "Core Web Vitals: Google's thresholds for a good page, and its statement that they align with what its ranking systems reward.", url: "https://developers.google.com/search/docs/appearance/core-web-vitals" },
  { who: "Lighthouse", what: "The connection used for every measurement here: Lighthouse's mobile preset, the slower quarter of 4G connections.", url: "https://github.com/GoogleChrome/lighthouse/blob/main/docs/throttling.md" },
  { who: "WonderNetwork", what: "Measured round-trip times from Washington DC to each visitor city, used as the delay between visitor and server.", url: "https://wondernetwork.com/pings/Washington" },
  { who: "Krate benchmarks", what: "Build time and server throughput for Krate and five other tools, with the harness that produced them.", url: "/docs/guides/benchmarks/" },
  { who: "Page load on migrated apps", what: "The method, every measurement behind this page, and the harness to run it on your own app.", url: "/docs/guides/migration-page-load/" },
];
