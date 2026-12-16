// Repo names never go to PostHog (owner decision on #230). Page addresses hold
// them (/repo/<name>), and posthog-js copies the address into many properties of
// every event, so the whole event is rewritten just before it is sent.

// Also matches the encoded form in /login?next=%2Frepo%2F<name>. A name ends at
// the next delimiter of its own encoding: an encoded path ends at %3F (?), %26 (&)
// or %23 (#), a plain one at ? & # or whitespace. `%2F` inside a plain path stays
// part of the name (/repo/a%2Fb).
const PLAIN = /\/repo\/[^/?&#\s"'<>]+/gi;
const ENCODED = /%2Frepo%2F(?:(?!%2F|%3F|%26|%23)[^/?&#\s"'<>])+/gi;

export function scrubRepoNames<T>(value: T): T {
  if (typeof value === "string") {
    return value.replace(PLAIN, "/repo/:name").replace(ENCODED, "%2Frepo%2F:name") as T;
  }
  if (Array.isArray(value)) return value.map(scrubRepoNames) as T;
  if (value && Object.getPrototypeOf(value) === Object.prototype) {
    return Object.fromEntries(
      Object.entries(value).map(([k, v]) => [scrubRepoNames(k), scrubRepoNames(v)]),
    ) as T;
  }
  return value;
}
