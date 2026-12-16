// Run with `npm test`. Pins the owner decision on #230: no repo name in analytics.
import { test } from "node:test";
import assert from "node:assert/strict";
import { scrubRepoNames } from "./analyticsScrub.ts";

const cases = [
  ["https://tokenmoth.com/repo/client-x", "https://tokenmoth.com/repo/:name"],
  ["/repo/client-x?since=7d&demo=arrival#top", "/repo/:name?since=7d&demo=arrival#top"],
  ["/repo/owner%2Fclient-x?since=7d", "/repo/:name?since=7d"],
  ["/repo/my%20client", "/repo/:name"],
  ["/login?next=%2Frepo%2Fclient-x", "/login?next=%2Frepo%2F:name"],
  ["/login?next=%2Frepo%2Fclient-x%3Fsince%3D7d&error=x", "/login?next=%2Frepo%2F:name%3Fsince%3D7d&error=x"],
  ["/login?next=%2Frepo%2Fowner%252Fclient-x", "/login?next=%2Frepo%2F:name"],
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
