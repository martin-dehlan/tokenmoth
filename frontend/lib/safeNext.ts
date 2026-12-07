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
