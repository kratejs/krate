export class KrateError extends Error {
  readonly code: string;
  readonly data: unknown;

  constructor(code: string, message: string, data: unknown = null) {
    super(message);
    this.name = "KrateError";
    this.code = code;
    this.data = data;
  }
}

/**
 * Whether `e` is a KrateError. A page can hold this module twice, once with its
 * own code and once with the stubs of host code, so the class alone does not
 * tell.
 */
export function isKrateError(e: unknown): e is KrateError {
  return (
    e instanceof KrateError ||
    (e instanceof Error && e.name === "KrateError" && typeof (e as { code?: unknown }).code === "string")
  );
}
