// Where to go after sign-in (`?next=`): a path on this site, never another
// host. Shared by /auth/callback and the login page, which carries it into
// the callback URL. A raw-string check missed `/\t/evil.com`: browsers drop
// tabs and newlines while parsing, so the Location became `//evil.com` (#302).
const BASE = "https://next.invalid";

export function safeNext(raw: string | null | undefined): string {
  if (!raw || !raw.startsWith("/")) return "/";
  // Control characters and backslashes never belong in a path we redirect to;
  // browsers strip or rewrite them, which is how `//host` sneaks in.
  if (/[\u0000-\u001f\u007f\\]/.test(raw)) return "/";
  let url: URL;
  try {
    url = new URL(raw, BASE);
  } catch {
    return "/";
  }
  if (url.origin !== BASE || url.pathname.startsWith("//")) return "/";
  return url.pathname + url.search + url.hash;
}

// Where the proxy sends a signed-out visitor: /login, carrying the page they
// opened as `next` so sign-in returns there (#306). Their own query belongs to
// that page, so it goes inside `next`, not onto /login. API routes get no
// `next`: they are fetched by the page, never opened, so a return there would
// show raw JSON.
export function loginPath(pathname: string, search: string): string {
  if (pathname === "/api" || pathname.startsWith("/api/")) return "/login";
  const next = safeNext(pathname + search);
  if (next === "/") return "/login";
  return `/login?${new URLSearchParams({ next })}`;
}

// /login after a failed callback: a fixed error code, and the `next` the
// sign-in started with, so the retry still returns to that page (#306).
// `next` must already have passed safeNext.
export function loginErrorPath(error: string, next: string): string {
  const q = new URLSearchParams({ error });
  if (next !== "/") q.set("next", next);
  return `/login?${q}`;
}
