// Repo names never go to PostHog (owner decision on #230). Page addresses hold
// them (/repo/<name>), and posthog-js copies the address into many properties of
// every event, so the whole event is rewritten just before it is sent.

// Everything after /repo/ goes, up to the query or hash: a name may hold ' & or a
// typed slash, and cutting too much is safe while cutting too little leaks.
const PLAIN = /\/repo\/[^?#\s]+/gi;
// The encoded form, as in /login?next=%2Frepo%2F<name>%3Fsince%3D7d.
const ENCODED = /%2Frepo%2F(?:(?!%3F|%23)[^&?#\s])+/gi;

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

// PostHog options that keep repo names out. `before_send` sees every event. The
// automatic captures read link texts, labels, pixels or error messages, and flag
// requests skip `before_send`, so they are off here whatever the PostHog project
// settings say. The app sends its own named events.
export const privacyOptions = {
  before_send: scrubRepoNames,
  autocapture: false,
  rageclick: false,
  capture_dead_clicks: false,
  capture_heatmaps: false,
  capture_exceptions: false,
  capture_performance: false,
  disable_session_recording: true,
  disable_surveys: true,
  disable_product_tours: true,
  disable_conversations: true,
  advanced_disable_flags: true,
} as const;
