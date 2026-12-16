// What the "limits" section of the dashboard computes (#346). Pure, tested in
// lib/limits.test.mjs.
import type { LimitWindow } from "./types";

export type LimitPart = { name: string; pct: number; color: string; detail?: string };

const REPO_COLORS = ["var(--chart-1)", "var(--chart-2)", "var(--chart-3)"];
const REST_COLOR = "var(--chart-4)";
const OTHER_COLOR = "var(--line-strong)";
const MAX_REPOS = 8;

/**
 * The used part of a window, largest repo first. Three repos get a color of their
 * own, the next ones share one, and everything past the eighth is one part.
 */
export function limitParts(w: LimitWindow): LimitPart[] {
  const repos = w.repos.filter((r) => r.pct > 0).sort((a, b) => b.pct - a.pct);
  const parts: LimitPart[] = repos.slice(0, MAX_REPOS).map((r, i) => ({
    name: r.repo,
    pct: r.pct,
    color: REPO_COLORS[i] ?? REST_COLOR,
  }));
  const rest = repos.slice(MAX_REPOS);
  if (rest.length > 0) {
    parts.push({
      name: `${rest.length} more ${rest.length === 1 ? "repo" : "repos"}`,
      pct: rest.reduce((a, r) => a + r.pct, 0),
      color: REST_COLOR,
      detail: rest.map((r) => r.repo).join(", "),
    });
  }
  if (w.otherPct > 0) parts.push({ name: "no repo known", pct: w.otherPct, color: OTHER_COLOR });
  return parts;
}

/** "resets Thu, Jan 15, 14:00", or "ended …" for a window that is over. */
export function limitReset(resetsAt: string, tz: string, now = Date.now()): string {
  const at = new Date(resetsAt);
  const opts: Intl.DateTimeFormatOptions = {
    weekday: "short",
    month: "short",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
    hourCycle: "h23",
  };
  let label: string;
  try {
    label = at.toLocaleString("en-US", { ...opts, timeZone: tz });
  } catch {
    label = `${at.toLocaleString("en-US", { ...opts, timeZone: "UTC" })} UTC`; // unknown tz cookie
  }
  return `${at.getTime() > now ? "resets" : "ended"} ${label}`;
}
