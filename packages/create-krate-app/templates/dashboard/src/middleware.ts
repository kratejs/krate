import { auth } from "./auth";

export function middleware(request: Request) {
  return auth.middleware(request);
}
