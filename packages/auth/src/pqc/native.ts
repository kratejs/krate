import { b64urlDecode } from "../bytes.js";
import type { Awaitable } from "../crypto/types.js";
import { krateHost } from "../host.js";

/**
 * Runs an operation in the Krate server's native code when the app runs under
 * it, and in JavaScript everywhere else or when the server cannot. Both give
 * the same bytes for the same input, so either side can pick up the other's.
 */
export function accelerated<T>(request: () => Record<string, unknown>, read: (reply: Record<string, unknown>) => T, fallback: () => Awaitable<T>): Awaitable<T> {
  const run = krateHost()?.crypto;
  if (!run) return fallback();
  return run(request()).then(read).catch(fallback);
}

/** A byte field of a reply. Throws, which selects the fallback, for anything else. */
export function replyBytes(value: unknown, length?: number): Uint8Array {
  if (typeof value !== "string") throw new Error("unexpected reply from the server");
  const bytes = b64urlDecode(value);
  if (length !== undefined && bytes.length !== length) throw new Error("unexpected reply from the server");
  return bytes;
}

export function replyBoolean(value: unknown): boolean {
  if (typeof value !== "boolean") throw new Error("unexpected reply from the server");
  return value;
}
