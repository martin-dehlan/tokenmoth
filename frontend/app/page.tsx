import { Suspense } from "react";
import Link from "next/link";
import RepoList from "@/components/RepoList";
import SuggestedMerges from "@/components/SuggestedMerges";
import RoiBadge from "@/components/RoiBadge";
import ModelBreakdown from "@/components/ModelBreakdown";
import TimezoneCookie from "@/components/TimezoneCookie";
import TopRail from "@/components/TopRail";
import AnnotatedChart from "@/components/AnnotatedChart";
import Optimizer from "@/components/Optimizer";
import Landing from "@/components/Landing";
import BudgetBanner from "@/components/BudgetBanner";
import LimitShare, { LimitShareSkeleton } from "@/components/LimitShare";
import OldEstimateNotice from "@/components/OldEstimateNotice";
import { fetchDashboard, fetchBudget, fetchGroupSuggestions, fetchLimits, fetchRepoGroups } from "@/lib/data";
import { fmtTokens, fmtUsd, fmtShare, fmtChartLabel, padSeriesToWindow, chartUnitLabel, distinctDays } from "@/lib/format";
import { PAGE_MAIN, WINDOWS } from "@/lib/ui";
import { verifiedAccessToken } from "@/lib/auth";
import { getTimezone } from "@/lib/tz";

export const dynamic = "force-dynamic";

const REPOS_HEADING = "repositories";

export default async function Dashboard(
  props: {
    searchParams: Promise<{ since?: string }>;
  }
) {
  const searchParams = await props.searchParams;
  const since = (WINDOWS as readonly string[]).includes(searchParams.since ?? "")
    ? searchParams.since!
    : "30d";
  const tz = await getTimezone();
  const token = await verifiedAccessToken();

  // Guests at the root get the marketing landing page; authenticated users get
  // the dashboard. Middleware lets "/" through unauthenticated for exactly this.
  if (!token) return <Landing />;

  // Dashboard + budget are independent — fetch them in parallel. (Monthly
  // budget is window-independent: always the current calendar month.)
  const [dashboard, budget, groups] = await Promise.all([
    fetchDashboard(token, since, tz),
    fetchBudget(token),
    fetchRepoGroups(token),
  ]);
  const { repos, series, models, trends, apiCostUsd, overheadByHook, mcpUsage, avgBaselineTokens, subagentTokens, subagentCostUsd, oldEstimateSessions, pricesAsOf, source, error } =
    dashboard;
  const live = source === "live";

  // Signed-in users never see demo data: if the API can't be reached, say so
  // explicitly instead of rendering fake numbers.
  if (source === "error") {
    return (
      <>
        <TopRail active="usage" since={since} />
        <main className={PAGE_MAIN}>
          <div
            role="alert"
            className="my-7 rounded-surface border border-line bg-surface shadow-surface px-4 sm:px-8 py-10 text-center"
          >
            <div className="text-[13px] font-medium text-warn mb-2">
              We couldn&apos;t reach the API
            </div>
            <p className="text-[12px] text-muted mb-1">
              Your usage data couldn&apos;t be loaded right now{error ? ` (${error})` : ""}.
            </p>
            <p className="text-[12px] text-muted mb-5">
              Your data is safe. This is a connection problem. Try reloading in a moment.
            </p>
            <a href={`/?since=${encodeURIComponent(since)}`} className="btn btn-accent">
              Retry
            </a>
          </div>
        </main>
      </>
    );
  }

  const grandTokens = repos.reduce((a, r) => a + r.totalTokens, 0);
  const grandSessions = repos.reduce((a, r) => a + r.sessions, 0);
  const grandCacheRead = repos.reduce((a, r) => a + r.cacheReadTokens, 0);
  const grandOverhead = repos.reduce((a, r) => a + r.hookOverheadTokens, 0);
  const overheadPct = grandTokens > 0 ? Math.round((grandOverhead / grandTokens) * 100) : 0;
  const ranked = [...repos].sort((a, b) => b.totalTokens - a.totalTokens);
  const activeDays = Math.max(1, distinctDays(series, tz));
  const avgPerDay = grandTokens / activeDays;
  // Calendar length of the window for the optimizer's monthly projection
  // ("at this pace") — falls back to active days for "all".
  const win = /^(\d+)([hd])$/.exec(since);
  const windowDays = win ? (win[2] === "h" ? Number(win[1]) / 24 : Number(win[1])) : activeDays;

  return (
    <>
      <TimezoneCookie />
      <TopRail active="usage" since={since} />

      <main className={PAGE_MAIN}>
        {!live && (
          <div className="mt-5 text-[11px] text-warn flex items-center gap-2">
            <span className="h-1.5 w-1.5 rounded-full bg-warn inline-block" />
            demo mode: these are sample numbers, not your usage. sign in and install the CLI to
            see live data.
          </div>
        )}

        {budget && <BudgetBanner budget={budget} />}
        {oldEstimateSessions > 0 && <OldEstimateNotice sessions={oldEstimateSessions} />}

        {/* one elevated surface */}
        <div className="my-7 rounded-surface border border-line bg-surface shadow-surface overflow-hidden">
          {/* HERO */}
          <section id="hero" className="px-4 sm:px-8 pt-8 pb-7">
            <div className="flex flex-col lg:flex-row lg:items-end gap-x-12 gap-y-6">
              <div className="shrink-0">
                <div className="text-[10px] uppercase tracking-label text-faint mb-2">
                  tokens · last {since} · excl. cache reads
                </div>
                <div className="font-mono font-medium text-ink text-[56px] leading-[0.9] tracking-hero tabular-nums">
                  {fmtTokens(grandTokens)}
                </div>
              </div>

              {/* floating annotations */}
              <ul className="flex flex-wrap gap-x-8 gap-y-2.5 lg:pb-2">
                <Annotation label="API equiv." value={fmtUsd(apiCostUsd)} accent />
                <RoiBadge apiCostUsd={apiCostUsd} since={since} />
                <Annotation label="repos" value={`${repos.length}`} />
                <Annotation label="avg / day" value={`${fmtTokens(avgPerDay)} tok`} />
                <Annotation label="sessions" value={`${grandSessions}`} />
                <Annotation label="cache reads" value={`${fmtTokens(grandCacheRead)} tok`} />
                <Annotation
                  label="overhead"
                  value={`~${overheadPct}%`}
                  title="estimated plugin/hook context injected per session"
                  hint="open a session for the per-plugin breakdown"
                />
                {subagentTokens > 0 && (
                  <Annotation
                    label="subagents"
                    value={`${fmtShare(subagentTokens, grandTokens)} · ${fmtUsd(subagentCostUsd)}`}
                    title={`${fmtTokens(subagentTokens)} of the tokens above were used by subagents`}
                  />
                )}
                {ranked[0] && <Annotation label="busiest" value={ranked[0].repo} />}
                {trends?.hasPrevious && trends.deltaPct !== null && (
                  <Annotation
                    label={`vs prev ${since}`}
                    value={`${trends.deltaPct >= 0 ? "▲" : "▼"} ${Math.abs(trends.deltaPct)}%`}
                  />
                )}
                {trends && trends.projectedMonthlyTokens > 0 && (
                  <Annotation
                    label="proj / mo"
                    value={`${fmtTokens(trends.projectedMonthlyTokens)} tok`}
                  />
                )}
              </ul>
            </div>
          </section>

          {/* CHART — zero-filled across the full window so the x-axis always
              spans the selected range. A fixed window (1h/5h/…) always renders
              the full axis, flat at 0 when nothing happened; only "all" with no
              data ever shows the empty state. */}
          <section className="px-4 sm:px-8 py-6 border-t border-hair">
            {(() => {
              const chartPoints = padSeriesToWindow(series, since, tz);
              return chartPoints.length > 0 ? (
                <AnnotatedChart
                  series={[
                    {
                      name: chartUnitLabel(since),
                      color: "var(--chart-1)",
                      values: chartPoints.map((p) => p.totalTokens),
                    },
                  ]}
                  xLabels={chartPoints.map((p) => fmtChartLabel(p.day, since, tz))}
                  format={fmtTokens}
                />
              ) : (
                <div className="text-[12px] text-faint py-10 text-center">
                  no activity yet
                </div>
              );
            })()}
          </section>

          {/* LIMITS — independent of the selected window: always the current week */}
          {live && (
            <section className="px-4 sm:px-8 pt-7 pb-7 border-t border-hair">
              <h2 className="text-2xs uppercase tracking-label text-muted mb-4">
                limits by repository
              </h2>
              <Suspense fallback={<LimitShareSkeleton />}>
                <LimitSection token={token} tz={tz} />
              </Suspense>
            </section>
          )}

          {/* MODELS */}
          {models.length > 0 && (
            <section className="px-4 sm:px-8 pt-7 pb-7 border-t border-hair">
              <h2 className="text-[10px] uppercase tracking-label text-muted mb-4">by model</h2>
              <ModelBreakdown models={models} pricesAsOf={pricesAsOf} />
            </section>
          )}

          {/* INSTRUMENTS */}
          <section id="instruments" className="px-4 sm:px-8 pt-7 pb-7 border-t border-hair">
            <div className="flex items-baseline justify-between mb-3">
              <h2
                id={REPOS_HEADING}
                tabIndex={-1}
                className="text-2xs uppercase tracking-label text-muted focus:outline-none"
              >
                repositories
              </h2>
              <div className="flex items-center gap-3">
                {ranked.length > 0 && (
                  <a
                    href={`/api/export?format=csv&since=${since}`}
                    className="btn text-muted"
                    download
                  >
                    export CSV
                  </a>
                )}
                <span className="text-[10px] tracking-label text-faint">
                  {repos.length} tracked {live ? "· live" : "· demo"}
                </span>
              </div>
            </div>

            {ranked.length === 0 ? (
              <div className="py-10 text-center flex flex-col items-center gap-3">
                <div className="text-[13px] text-muted">No data yet — let&apos;s get you set up.</div>
                <Link href="/onboarding" className="btn btn-accent">
                  Get started →
                </Link>
              </div>
            ) : (
              <RepoList
                repos={ranked}
                groups={live ? groups : []}
                suggestions={
                  live && (
                    <Suspense fallback={null}>
                      <Suggestions token={token} />
                    </Suspense>
                  )
                }
              />
            )}
          </section>

          {/* OPTIMIZER — what to act on, ordered by impact (#153/#154) */}
          {(mcpUsage.length > 0 || overheadByHook.length > 0) && (
            <section className="px-4 sm:px-8 pt-7 pb-7 border-t border-hair">
              <div className="flex items-baseline justify-between mb-4">
                <h2 className="text-[10px] uppercase tracking-label text-muted">optimizer</h2>
                <span className="text-[10px] tracking-label text-faint">
                  last {since} · what to disable
                </span>
              </div>
              <Optimizer
                mcpUsage={mcpUsage}
                hooks={overheadByHook}
                windowDays={windowDays}
                avgBaselineTokens={avgBaselineTokens}
              />
            </section>
          )}
        </div>

        <footer className="pb-10 text-[11px] text-faint">
          tracked via Claude Code SessionEnd hook
        </footer>
      </main>
    </>
  );
}

// Streams in after the page: the card is optional, so its query never holds up
// the dashboard, and it starts only once the dashboard's own requests are done.
async function Suggestions({ token }: { token: string }) {
  const suggestions = await fetchGroupSuggestions(token);
  return <SuggestedMerges suggestions={suggestions} returnFocusId={REPOS_HEADING} />;
}

// Streams in as well: a slow or failed read costs this section only.
async function LimitSection({ token, tz }: { token: string; tz: string }) {
  return <LimitShare limits={await fetchLimits(token)} tz={tz} />;
}

function Annotation({
  label,
  value,
  accent,
  title,
  hint,
}: {
  label: string;
  value: string;
  accent?: boolean;
  title?: string;
  hint?: string;
}) {
  return (
    <li className="flex flex-wrap items-baseline gap-2" title={title}>
      <span
        className={`h-1 w-1 rounded-full shrink-0 translate-y-[-2px] ${accent ? "bg-accent" : "bg-line-strong"}`}
      />
      <span className="text-[11px] text-muted">{label}</span>
      <span
        className={`tabular-nums font-mono ${accent ? "text-[14px] text-accent font-medium" : "text-[13px] text-ink"}`}
      >
        {value}
      </span>
      {/* hover-only tooltips are invisible on touch — surface the hint as text */}
      {hint && <span className="basis-full pl-3 text-[10px] text-faint">{hint}</span>}
    </li>
  );
}
