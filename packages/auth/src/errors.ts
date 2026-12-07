export class AuthError extends Error {
  readonly code: string;
  /** The same value as `code`, under the name Auth.js uses (`error.type === "CredentialsSignin"`). */
  readonly type: string;
  readonly status: number;

  constructor(code: string, message?: string, status = 400) {
    super(message ?? code);
    this.name = "AuthError";
    this.code = code;
    this.type = code;
    this.status = status;
  }
}
