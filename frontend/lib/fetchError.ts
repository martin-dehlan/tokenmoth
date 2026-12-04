// Fixed, user-facing sentences for failures (invariant 5): the raw cause (a
// status, a thrown fetch error, provider text) goes to the log, never onto the
// screen or into a URL. Pure and client-safe, so components import it too;
// tested in lib/fetchError.test.mjs.

export type ReadFailure = { status: number } | { thrown: unknown };

/**
 * Sentence for a failed API read, logged under `[data] <where>`. Lowercase:
 * callers put it inside a line ("demo mode: …", "… (…)").
 */
export function readFailure(where: string, f: ReadFailure): string {
  if ("status" in f) {
    console.error(`[data] ${where}: API responded ${f.status}`);
    return f.status === 401 || f.status === 403 ? "your session expired" : "the API is unavailable";
  }
  console.error(`[data] ${where}: request failed`, f.thrown);
  return "the API is unreachable";
}

/** An error whose message was written for the user and may be shown as is. */
export class UserFacingError extends Error {}

/** The message to show for a caught error: its own only when written for the user. */
export function shownMessage(e: unknown, fallback: string): string {
  return e instanceof UserFacingError ? e.message : fallback;
}
