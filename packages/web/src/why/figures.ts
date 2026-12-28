import { bytes, migrated, result, median } from "./data";

// Every figure below is read from the published benchmark run or from a cited
// study, so the page cannot drift from its sources.
// They name no city, so they are the ones of Lighthouse's mobile preset.
export function at(id: string, target: "next" | "krate") {
  return result(id, target, "lighthouse-mobile");
}
// The typical site: medians over the public page of each migrated app.
// Blocking time is how long the page keeps the phone from responding.
export const calmerBy = median(migrated.map((s) => 1 - at(s.id, "krate").blockingMs / Math.max(1, at(s.id, "next").blockingMs)));
export const lessCode = median(migrated.map((s) => 1 - bytes(s.id, "krate").js / bytes(s.id, "next").js));
export const fewestEdits = Math.min(...migrated.map((s) => s.changes ?? 0));
export const mostEdits = Math.max(...migrated.map((s) => s.changes ?? 0));
export const longestFrozen = Math.max(...migrated.flatMap((s) => [at(s.id, "next").blockingMs, at(s.id, "krate").blockingMs]));

const DELOITTE = "https://www.deloitte.com/ie/en/services/consulting/research/milliseconds-make-millions.html";
export const STUDIES = [
  { id: "retail", name: "retail brands", uplift: 0.084, what: "Deloitte found that when retailers' mobile sites were 0.1 seconds faster, 8.4% more visits ended in an order.", url: DELOITTE },
  { id: "vodafone", name: "Vodafone", uplift: 0.08, what: "Vodafone sold 8% more from a page whose main content came up 31% sooner, in a test against the old page.", url: "https://web.dev/case-studies/vodafone" },
  { id: "travel", name: "travel brands", uplift: 0.101, what: "Deloitte found that when travel brands' mobile sites were 0.1 seconds faster, 10.1% more visits ended in a booking.", url: DELOITTE },
];
