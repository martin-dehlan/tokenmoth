// Run with `npm test` (Node 22.18+ / 24 loads the .ts module natively). These
// helpers moved out of lib/data.ts (#282), which is server only and cannot be
// loaded here; the numbers on the dashboard come from them.
import { test } from "node:test";
import assert from "node:assert/strict";
import {
  breakerLoad,
  chartUnitLabel,
  distinctDays,
  fmtTokens,
  fmtUsd,
  padSeriesToWindow,
  relativeTime,
} from "./format.ts";

const point = (day, totalTokens) => ({
  day,
  sessions: 1,
  inputTokens: totalTokens,
  outputTokens: 0,
  cacheReadTokens: 0,
  cacheCreationTokens: 0,
  totalTokens,
  costUsd: 0,
});

test("fmtTokens and fmtUsd", () => {
  assert.equal(fmtTokens(900), "900");
  assert.equal(fmtTokens(1_500), "1.5K");
  assert.equal(fmtTokens(2_340_000), "2.3M");
  assert.equal(fmtUsd(3.456), "$3.46");
});

test("relativeTime counts back from now and passes demo labels through", () => {
  assert.equal(relativeTime(new Date(Date.now() - 5 * 60_000).toISOString()), "5m ago");
  assert.equal(relativeTime(new Date(Date.now() - 3 * 86_400_000).toISOString()), "3d ago");
  assert.equal(relativeTime("2h ago"), "2h ago");
});

test("breakerLoad thresholds", () => {
  assert.equal(breakerLoad(10), "low");
  assert.equal(breakerLoad(20), "mid");
  assert.equal(breakerLoad(40), "high");
  assert.equal(breakerLoad(50), "tripped");
});

test("chartUnitLabel matches the display bins", () => {
  assert.equal(chartUnitLabel("1h"), "tokens / 5 min");
  assert.equal(chartUnitLabel("24h"), "tokens / hr");
  assert.equal(chartUnitLabel("30d"), "tokens / day");
  assert.equal(chartUnitLabel("90d"), "tokens / 3 d");
});

test("distinctDays counts calendar days in the viewer's zone, not buckets", () => {
  // 23:30 and 00:30 UTC are two UTC days but one day in New York.
  const pts = [point("2026-12-01T23:30:00Z", 1), point("2026-12-02T00:30:00Z", 1)];
  assert.equal(distinctDays(pts, "UTC"), 2);
  assert.equal(distinctDays(pts, "America/New_York"), 1);
  assert.equal(distinctDays([], "UTC"), 0);
});

test("padSeriesToWindow zero-fills 30 local days and keeps the total", () => {
  const today = new Date().toISOString();
  const out = padSeriesToWindow([point(today, 4_900)], "30d", "UTC");
  assert.equal(out.length, 30);
  assert.equal(out.reduce((a, p) => a + p.totalTokens, 0), 4_900);
  assert.equal(out.at(-1).totalTokens, 4_900);
});

test("padSeriesToWindow sums minute buckets into 5-minute bins for 1h", () => {
  const now = Date.now();
  const out = padSeriesToWindow(
    [point(new Date(now - 60_000).toISOString(), 10), point(new Date(now - 120_000).toISOString(), 5)],
    "1h",
    "UTC",
  );
  assert.ok(out.length >= 12 && out.length <= 13);
  assert.equal(out.reduce((a, p) => a + p.totalTokens, 0), 15);
});

test("padSeriesToWindow leaves 'all' unchanged", () => {
  const pts = [point("2026-01-01T00:00:00Z", 1)];
  assert.equal(padSeriesToWindow(pts, "all"), pts);
});
