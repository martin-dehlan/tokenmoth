// Shapes the dashboard renders. Types only, so server reads (lib/data.ts) and
// client components share them without pulling server code into the browser.

import type { GroupSuggestion, RepoGroup } from "./repoGroups";
export type { GroupSuggestion, RepoGroup };

export type RepoUsage = {
  repo: string;
  sessions: number;
  inputTokens: number;
  outputTokens: number;
  cacheReadTokens: number;
  cacheCreationTokens: number;
  hookOverheadTokens: number; // est. plugin/MCP/hook context overhead (#80)
  totalTokens: number;
  costUsd: number; // authoritative, computed server-side
  lastActive: string; // ISO 8601 from the API, or a label in demo data
};

export type ReposResult = {
  repos: RepoUsage[];
  since: string;
  source: "live" | "demo";
  error?: string;
};

export type Load = "low" | "mid" | "high" | "tripped";

export type Budget = { budgetUsd: number; spendUsd: number; pct: number };

/** One limit window of Claude Code (#346). Percentages are of the whole limit. */
export type LimitWindow = {
  usedPct: number;
  resetsAt: string; // ISO 8601; in the past once the window is over
  repos: { repo: string; pct: number }[];
  otherPct: number; // used, but no repo known
};
export type Limits = { on: boolean; fiveHour: LimitWindow | null; sevenDay: LimitWindow | null };

export type SeriesPoint = {
  day: string; // ISO 8601 or YYYY-MM-DD
  sessions: number;
  inputTokens: number;
  outputTokens: number;
  cacheReadTokens: number;
  cacheCreationTokens: number;
  totalTokens: number;
  costUsd: number;
};

export type SeriesResult = {
  repo: string;
  since: string;
  points: SeriesPoint[];
  source: "live" | "demo";
  error?: string;
};

export type ModelUsage = {
  model: string;
  sessions: number;
  totalTokens: number;
  inputTokens: number;
  outputTokens: number;
  cacheReadTokens: number;
  cacheCreationTokens: number;
  priceListed: boolean; // false: version not on the price list, fallback price used (#344)
};

export type Trends = {
  currentTokens: number;
  previousTokens: number;
  hasPrevious: boolean;
  deltaPct: number | null;
  dailyAvgTokens: number;
  projectedMonthlyTokens: number;
  currentSessions: number;
  previousSessions: number;
};

export type HookOverhead = { hook: string; tokens: number; sessions: number };

// Loaded-vs-called rollup per MCP server (#153). Only sessions ingested by a
// call-tracking CLI count — older rows can't tell "never called" from "unknown".
export type McpUsage = {
  server: string;
  sessionsLoaded: number;
  sessionsCalled: number;
  calls: number;
};

export type DashboardData = {
  repos: RepoUsage[];
  series: SeriesPoint[];
  models: ModelUsage[];
  trends: Trends | null;
  apiCostUsd: number; // API pay-as-you-go equivalent for the window (#72)
  overheadByHook: HookOverhead[]; // overhead tokens per plugin/hook (#85)
  mcpUsage: McpUsage[]; // loaded vs called per MCP server (#153)
  avgBaselineTokens: number; // avg measured first-call context (#152)
  subagentTokens: number; // part of the window's tokens used by subagents (#344)
  subagentCostUsd: number;
  oldEstimateSessions: number; // counted by a CLI before #344, not imported again
  pricesAsOf: string | null; // day the API's price table was checked
  // "demo" is only ever returned for anonymous visitors; for signed-in users an
  // unreachable/failing API yields "error" with empty data — never fake data.
  source: "live" | "demo" | "error";
  error?: string;
};

export type SessionUsage = {
  sessionId: string;
  repo: string;
  model: string | null;
  totalTokens: number;
  inputTokens: number;
  outputTokens: number;
  cacheReadTokens: number;
  cacheCreationTokens: number;
  hookOverheadTokens: number;
  hookOverheadBreakdown: Record<string, number>;
  mcpServers: string[]; // MCP server names active for the project (#106)
  mcpCalls: Record<string, number>; // tool calls per MCP server (#153)
  baselineTokens: number; // measured first-call context (#152)
  turnCount: number; // real API calls; 0 = row predates call tracking
  endedAt: string;
  source: string; // "claude_code_hook" (default) | "desktop_mcp" (#82)
  subagentTokens: number; // part of totalTokens used by subagents (#344)
  oldEstimate: boolean; // counted by a CLI before #344, not imported again
};

// Detail = list shape + the per-turn series for the Cost Anatomy chart (#152).
// Each entry is [input, cacheRead, cacheCreation, output] for one API call of the
// main thread; subagentUsage is the same four for all subagents together.
export type SessionDetail = SessionUsage & { turnUsage: number[][]; subagentUsage: number[] };
