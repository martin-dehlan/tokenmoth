// Pure presentation helpers: number and time formatting, chart window padding,
// chart colors. No imports but types, so client components use them and
// `node --test` loads this file directly (lib/format.test.mjs).

import type { Load, SeriesPoint } from "./types";

// Breaker "load" = spend against a soft monthly cap.
export function breakerLoad(costUsd: number, capUsd = 50): Load {
  const ratio = costUsd / capUsd;
  if (ratio >= 1) return "tripped";
  if (ratio >= 0.6) return "high";
  if (ratio >= 0.3) return "mid";
  return "low";
}

export function fmtTokens(n: number): string {
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(1)}M`;
  if (n >= 1_000) return `${(n / 1_000).toFixed(1)}K`;
  return `${n}`;
}

export function fmtUsd(n: number): string {
  return `$${n.toFixed(2)}`;
}

// Part of a total as a whole percentage; a small part never reads as nothing.
export function fmtShare(part: number, total: number): string {
  const p = total > 0 ? (part / total) * 100 : 0;
  return p >= 1 ? `${Math.round(p)}%` : p > 0 ? "<1%" : "0%";
}

// ISO timestamp -> "2m ago". Non-date strings (demo labels) pass through.
export function relativeTime(value: string): string {
  const t = Date.parse(value);
  if (Number.isNaN(t)) return value;
  const s = Math.max(0, Math.floor((Date.now() - t) / 1000));
  if (s < 60) return `${s}s ago`;
  const m = Math.floor(s / 60);
  if (m < 60) return `${m}m ago`;
  const h = Math.floor(m / 60);
  if (h < 24) return `${h}h ago`;
  return `${Math.floor(h / 24)}d ago`;
}

// Axis label for a bucket instant, rendered in the viewer's timezone `tz`
// (IANA, e.g. "Europe/Berlin"). Hour windows show local HH:mm, day windows show
// local MM-DD. All formatting is tz-explicit because this runs server-side (SSR),
// where the ambient timezone is the server's (UTC), not the viewer's.
export function fmtChartLabel(dayStr: string, since: string, tz = "UTC"): string {
  const t = Date.parse(dayStr);
  if (Number.isNaN(t)) return dayStr;
  if (/\dh$/.test(since)) {
    return new Intl.DateTimeFormat("en-GB", {
      timeZone: tz, hour: "2-digit", minute: "2-digit", hour12: false,
    }).format(t);
  }
  return new Intl.DateTimeFormat("en-CA", {
    timeZone: tz, month: "2-digit", day: "2-digit",
  }).format(t);
}

// ---- chart window padding & re-bucketing ----------------------------------
// Two problems with the raw series for charting:
//   1) the backend omits empty buckets, so the x-axis only spanned the data
//      extent (an 18-min burst looked like the whole "5h" window);
//   2) the backend's grouping is too fine for short windows (1h/5h come back at
//      minute resolution → 60 / 300 points, unreadable).
// So for display we pick a sensible bin per window (~12–30 points), re-aggregate
// the backend buckets into those bins (summing), and zero-fill the full window.
// Display bins are always ≥ the backend's grouping, so summing is sound. "all"
// is unbounded and returned unchanged.

const MINUTE = 60_000;
const HOUR = 3_600_000;
const DAY = 86_400_000;

// Display bin size per window (must be ≥ the backend grouping unit).
function bucketMs(since: string): number {
  switch (since) {
    case "1h": return 5 * MINUTE; //   12 pts
    case "5h": return 15 * MINUTE; //  20 pts
    case "12h": return HOUR; //        12 pts
    case "24h": return HOUR; //        24 pts
    case "90d": return 3 * DAY; //     30 pts
    default: return DAY; //  7d → 7, 30d → 30
  }
}

// Human label for the chart's y-unit, matching bucketMs above.
export function chartUnitLabel(since: string): string {
  switch (since) {
    case "1h": return "tokens / 5 min";
    case "5h": return "tokens / 15 min";
    case "12h":
    case "24h": return "tokens / hr";
    case "90d": return "tokens / 3 d";
    default: return /\dh$/.test(since) ? "tokens / hr" : "tokens / day";
  }
}

// Window length in ms, or null for "all"/unbounded.
function windowMs(since: string): number | null {
  const m = /^(\d+)([hd])$/.exec(since);
  if (!m) return null;
  const n = Number(m[1]);
  return m[2] === "h" ? n * HOUR : n * DAY;
}

function emptyPoint(day: string): SeriesPoint {
  return {
    day,
    sessions: 0,
    inputTokens: 0,
    outputTokens: 0,
    cacheReadTokens: 0,
    cacheCreationTokens: 0,
    totalTokens: 0,
    costUsd: 0,
  };
}

// Sum b's numeric fields into a (a's day/bin label is kept).
function addPoints(a: SeriesPoint, b: SeriesPoint): SeriesPoint {
  return {
    day: a.day,
    sessions: a.sessions + b.sessions,
    inputTokens: a.inputTokens + b.inputTokens,
    outputTokens: a.outputTokens + b.outputTokens,
    cacheReadTokens: a.cacheReadTokens + b.cacheReadTokens,
    cacheCreationTokens: a.cacheCreationTokens + b.cacheCreationTokens,
    totalTokens: a.totalTokens + b.totalTokens,
    costUsd: a.costUsd + b.costUsd,
  };
}

// Distinct calendar days present in a series, regardless of bucket granularity.
// "avg / day" must divide by real days — for hour windows the buckets are
// minutes/hours, not days, so series.length would be wrong.
export function distinctDays(points: SeriesPoint[], tz = "UTC"): number {
  return new Set(points.map((p) => localDayKey(Date.parse(p.day), tz))).size;
}

// ---- timezone-aware local-day helpers (DST-safe) --------------------------
// Day-level charts must bucket by the viewer's local calendar day, not by UTC
// midnight. These compute local days in an IANA `tz` explicitly (no reliance on
// the server's ambient timezone).

// "YYYY-MM-DD" for an instant, as seen in `tz`.
function localDayKey(epoch: number, tz: string): string {
  return new Intl.DateTimeFormat("en-CA", {
    timeZone: tz, year: "numeric", month: "2-digit", day: "2-digit",
  }).format(epoch);
}

// Offset (ms east of UTC) that `tz` has at instant `epoch`.
function tzOffsetMs(epoch: number, tz: string): number {
  const p = new Intl.DateTimeFormat("en-US", {
    timeZone: tz, hour12: false,
    year: "numeric", month: "2-digit", day: "2-digit",
    hour: "2-digit", minute: "2-digit", second: "2-digit",
  }).formatToParts(epoch);
  const m: Record<string, number> = {};
  for (const x of p) if (x.type !== "literal") m[x.type] = Number(x.value);
  const hour = m.hour === 24 ? 0 : m.hour; // some engines emit "24" for midnight
  const asUtc = Date.UTC(m.year, m.month - 1, m.day, hour, m.minute, m.second);
  return asUtc - epoch + (epoch % 1000); // ignore sub-second drift
}

// Epoch ms of local midnight for the calendar day named by `key` (YYYY-MM-DD).
function localMidnightFromKey(key: string, tz: string): number {
  const baseUtc = Date.parse(key + "T00:00:00Z");
  let guess = baseUtc - tzOffsetMs(baseUtc, tz);
  if (localDayKey(guess, tz) !== key) guess = baseUtc - tzOffsetMs(guess, tz);
  return guess;
}

// Ordered local-day keys covering [startEpoch, endEpoch] inclusive.
function eachLocalDay(startEpoch: number, endEpoch: number, tz: string): string[] {
  const endKey = localDayKey(endEpoch, tz);
  const keys: string[] = [];
  let key = localDayKey(startEpoch, tz);
  for (let i = 0; i < 400; i++) {
    keys.push(key);
    if (key === endKey) break;
    // +36h overshoots one calendar day (DST shifts ≤2h), then snap to midnight.
    key = localDayKey(localMidnightFromKey(key, tz) + 36 * HOUR, tz);
  }
  return keys;
}

export function padSeriesToWindow(points: SeriesPoint[], since: string, tz = "UTC"): SeriesPoint[] {
  const win = windowMs(since);
  if (win === null) return points; // "all" — keep the data extent
  const step = bucketMs(since);
  const now = Date.now();

  // Sub-day windows (1h/5h/12h/24h): bucket by absolute instant (epoch floor).
  // Boundaries are tz-agnostic; only the labels need the tz, applied later.
  if (step < DAY) {
    const end = Math.floor(now / step) * step;
    const start = Math.floor((now - win) / step) * step;
    const byBucket = new Map<number, SeriesPoint>();
    for (const p of points) {
      const t = Date.parse(p.day);
      if (Number.isNaN(t)) continue;
      const b = Math.floor(t / step) * step;
      const prev = byBucket.get(b);
      byBucket.set(b, prev ? addPoints(prev, p) : { ...p, day: new Date(b).toISOString() });
    }
    const out: SeriesPoint[] = [];
    for (let t = start; t <= end; t += step) {
      out.push(byBucket.get(t) ?? emptyPoint(new Date(t).toISOString()));
    }
    return out;
  }

  // Day-or-coarser windows (7d/30d/90d): bucket by LOCAL calendar day in `tz`,
  // so day boundaries and the x-axis match the viewer's clock, not UTC.
  const daysCount = Math.round(win / DAY);
  const daysPerBin = Math.round(step / DAY); // 1 for 7d/30d, 3 for 90d
  const dayKeys = eachLocalDay(now - (daysCount - 1) * DAY, now, tz);

  // Sum backend points (already at local-midnight instants) into their day key.
  const byDay = new Map<string, SeriesPoint>();
  for (const p of points) {
    const t = Date.parse(p.day);
    if (Number.isNaN(t)) continue;
    const key = localDayKey(t, tz);
    const prev = byDay.get(key);
    byDay.set(key, prev ? addPoints(prev, p) : { ...p });
  }

  // Build the grid, grouping consecutive local days into bins of `daysPerBin`.
  const out: SeriesPoint[] = [];
  for (let i = 0; i < dayKeys.length; i += daysPerBin) {
    const chunk = dayKeys.slice(i, i + daysPerBin);
    const dayIso = new Date(localMidnightFromKey(chunk[0], tz)).toISOString();
    let acc = emptyPoint(dayIso);
    for (const k of chunk) {
      const pt = byDay.get(k);
      if (pt) acc = { ...addPoints(acc, pt), day: dayIso };
    }
    out.push(acc);
  }
  return out;
}

// Color per model family. Resolved through the --chart-* tokens in globals.css
// so light and dark themes each get an appropriate palette.
export function modelColor(model: string): string {
  const m = model.toLowerCase();
  if (m.includes("opus")) return "var(--chart-2)"; // navy
  if (m.includes("sonnet")) return "var(--chart-1)"; // teal
  if (m.includes("haiku")) return "var(--chart-3)"; // amber
  return "var(--chart-4)"; // gray
}

// Gauge fill colors cycled per instrument row (teal / navy / amber / gray).
export const INSTRUMENT_COLORS = [
  "var(--chart-1)",
  "var(--chart-2)",
  "var(--chart-3)",
  "var(--chart-4)",
] as const;
