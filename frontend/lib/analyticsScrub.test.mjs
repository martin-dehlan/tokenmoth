// Run with `npm test`. Pins the owner decision on #230: no repo name in analytics.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { privacyOptions, scrubRepoNames } from "./analyticsScrub.ts";

const cases = [
  ["https://tokenmoth.com/repo/client-x", "https://tokenmoth.com/repo/:name"],
  ["/repo/client-x?since=7d&demo=arrival#top", "/repo/:name?since=7d&demo=arrival#top"],
  ["/repo/owner%2Fclient-x?since=7d", "/repo/:name?since=7d"],
  ["/repo/my%20client", "/repo/:name"],
  ["/login?next=%2Frepo%2Fclient-x", "/login?next=%2Frepo%2F:name"],
  ["/login?next=%2Frepo%2Fclient-x%3Fsince%3D7d&error=x", "/login?next=%2Frepo%2F:name%3Fsince%3D7d&error=x"],
  ["/login?next=%2Frepo%2Fowner%252Fclient-x", "/login?next=%2Frepo%2F:name"],
  // encodeURIComponent leaves the apostrophe raw; the others are typed by hand.
  ["/repo/bob's-app?since=7d", "/repo/:name?since=7d"],
  ["/repo/owner/client-x", "/repo/:name"],
  ["/repo/R&D-secret", "/repo/:name"],
  ["/login?next=%2Frepo%2Fbob's-app", "/login?next=%2Frepo%2F:name"],
  ["/login?next=%2Frepo%2Fowner%2Fclient-x", "/login?next=%2Frepo%2F:name"],
  ["/login?next=%2Frepo%2FR%26D-secret&error=x", "/login?next=%2Frepo%2F:name&error=x"],
  // Nothing to hide: unchanged.
  ["https://tokenmoth.com/?since=7d", "https://tokenmoth.com/?since=7d"],
  ["/session/abc", "/session/abc"],
  ["https://github.com/martin-dehlan/tokenmoth", "https://github.com/martin-dehlan/tokenmoth"],
];
for (const [input, want] of cases) {
  test(`scrubs ${input}`, () => assert.equal(scrubRepoNames(input), want));
}

test("rewrites every nested value and key, and keeps the rest", () => {
  const at = new Date(0);
  const event = {
    event: "$pageview",
    timestamp: at,
    properties: { $current_url: "https://tokenmoth.com/repo/client-x", $pathname: "/repo/client-x", pct: 85, ok: true, none: null },
    $set_once: { $initial_current_url: "https://tokenmoth.com/repo/client-x" },
    list: [{ "/repo/client-x": ["/repo/client-x"] }],
  };
  const out = scrubRepoNames(event);
  assert.doesNotMatch(JSON.stringify(out), /client-x/);
  assert.equal(out.timestamp, at);
  assert.deepEqual([out.properties.pct, out.properties.ok, out.properties.none], [85, true, null]);
});

test("PostHog starts with the scrubber on and every automatic capture off", () => {
  const { before_send, ...flags } = privacyOptions;
  assert.equal(before_send, scrubRepoNames);
  assert.deepEqual(flags, {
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
  });
  // The provider is a client component, so its use of the options is read from source.
  const provider = readFileSync(new URL("../components/PostHogProvider.tsx", import.meta.url), "utf8");
  assert.match(provider, /posthog\.init\(KEY, \{[^}]*\.\.\.privacyOptions,\s*\}\)/);
});
