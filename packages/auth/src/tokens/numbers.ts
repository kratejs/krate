import { AuthError } from "../errors.js";

/** Returns `value` (or `fallback` when undefined) after requiring a finite number; `positive` also excludes 0. */
export function numberOption(value: unknown, fallback: number, name: string, positive = false): number {
  const n = value === undefined ? fallback : value;
  if (typeof n !== "number" || !Number.isFinite(n) || (positive ? n <= 0 : n < 0)) {
    throw new AuthError("Configuration", `${name} must be a finite number ${positive ? "greater than 0" : "of 0 or more"}`, 500);
  }
  return n;
}
