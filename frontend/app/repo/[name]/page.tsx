import Link from "next/link";
import TopRail from "@/components/TopRail";
import AnnotatedChart from "@/components/AnnotatedChart";
import SessionList from "@/components/SessionList";
import RevealOnView from "@/components/RevealOnView";
import GroupControls, { MemberOfGroup } from "@/components/GroupControls";
import { groupOf, parentGroup } from "@/lib/repoGroups";
import { fetchRepoSeries, fetchSessions, fetchRepoGroups } from "@/lib/data";
import { fmtTokens, fmtChartLabel, padSeriesToWindow, distinctDays } from "@/lib/format";
import { PAGE_MAIN, WINDOWS } from "@/lib/ui";
import { createClient } from "@/lib/supabase/server";
import { getTimezone } from "@/lib/tz";

export const dynamic = "force-dynamic";

export default async function RepoDetail(
  props: {
    params: Promise<{ name: string }>;
    searchParams: Promise<{ since?: string; demo?: string }>;
  }
) {
  const searchParams = await props.searchParams;
  const params = await props.params;
  const name = decodeURIComponent(params.name);
  // Demo-only: ?demo=arrival makes the session list stage one new-row arrival
  // for the product tour. No effect in normal use.
  const demoArrival = searchParams.demo === "arrival";
  const since = (WINDOWS as readonly string[]).includes(searchParams.since ?? "")
    ? searchParams.since!
    : "30d";
  const tz = await getTimezone();
  const supabase = await createClient();
  const {
    data: { session },
  } = await supabase.auth.getSession();
  const [{ points, source, error }, sessions, groups] = await Promise.all([
    fetchRepoSeries(session?.access_token ?? "", name, since, tz),
    fetchSessions(session?.access_token ?? "", since, name),
    fetchRepoGroups(session?.access_token ?? ""),
  ]);
  const live = source === "live";
  // If this repo is actually a group, surface its members + unmerge controls;
  // if it is a raw repo merged into a group, say which and offer to pull it out.
  const group = groupOf(groups, name);
  const parent = group ? undefined : parentGroup(groups, name);

  const sum = points.reduce(
    (a, p) => ({
      tokens: a.tokens + p.totalTokens,
      sessions: a.sessions + p.sessions,
      input: a.input + p.inputTokens,
      output: a.output + p.outputTokens,
      cread: a.cread + p.cacheReadTokens,
      ccreate: a.ccreate + p.cacheCreationTokens,
    }),
    { tokens: 0, sessions: 0, input: 0, output: 0, cread: 0, ccreate: 0 },
  );
  const activeDays = distinctDays(points, tz);
  const chartPoints = padSeriesToWindow(points, since, tz);

  const breakdown = [
    { label: "input", v: sum.input, color: "var(--chart-1)" },
    { label: "output", v: sum.output, color: "var(--chart-2)" },
    { label: "cache read", v: sum.cread, color: "var(--chart-3)" },
    { label: "cache write", v: sum.ccreate, color: "var(--chart-4)" },
  ];
  const tmax = Math.max(1, ...breakdown.map((b) => b.v));

  return (
    <>
      <TopRail active="models" since={since} />

      <main className={PAGE_MAIN}>
        {!live && (
          <div className="mt-5 text-[11px] text-warn flex items-center gap-2">
            <span className="h-1.5 w-1.5 rounded-full bg-warn inline-block" />
            demo mode: {error ?? "no live connection"}.
          </div>
        )}

        <div className="my-7 rounded-surface border border-line bg-surface shadow-surface overflow-hidden">
          {/* HERO */}
          <section className="px-4 sm:px-8 pt-8 pb-7">
            <div className="flex flex-wrap items-center gap-2 mb-4">
              <Link href="/" className="btn text-muted">
                ◀ <span className="text-ink">panel</span>
              </Link>
              <span className="font-mono text-[13px] text-faint min-w-0 break-all">/{name}</span>
            </div>

            {group && (
              <div className="mb-5">
                <GroupControls group={group.group} members={group.members} />
              </div>
            )}
            {parent && (
              <div className="mb-5">
                <MemberOfGroup repo={name} group={parent.group} />
              </div>
            )}

            <div className="flex flex-col lg:flex-row lg:items-end gap-x-12 gap-y-6">
              <div className="shrink-0">
                <div className="text-[10px] uppercase tracking-label text-faint mb-2">
                  tokens · last {since}
                </div>
                <div className="font-mono font-medium text-ink text-[56px] leading-[0.9] tracking-hero tabular-nums">
                  {fmtTokens(sum.tokens)}
                </div>
              </div>
              <ul className="flex flex-wrap gap-x-8 gap-y-2.5 lg:pb-2">
                <Annotation label="sessions" value={`${sum.sessions}`} />
                <Annotation label="avg / day" value={`${fmtTokens(sum.tokens / Math.max(1, activeDays))} tok`} />
                <Annotation label="active days" value={`${activeDays}`} />
              </ul>
            </div>
          </section>

          {/* CHART — zero-filled across the full window so the x-axis always
              spans the selected range, flat at 0 when nothing happened. Only
              "all" with no data ever shows the empty state. */}
          <section className="px-4 sm:px-8 py-6 border-t border-hair">
            {chartPoints.length > 0 ? (
              <AnnotatedChart
                series={[
                  { name: "total", color: "var(--chart-1)", values: chartPoints.map((p) => p.totalTokens) },
                  { name: "input", color: "var(--chart-2)", dashed: true, values: chartPoints.map((p) => p.inputTokens) },
                  { name: "output", color: "var(--chart-3)", dashed: true, values: chartPoints.map((p) => p.outputTokens) },
                ]}
                xLabels={chartPoints.map((p) => fmtChartLabel(p.day, since, tz))}
                format={fmtTokens}
              />
            ) : (
              <div className="text-[12px] text-faint py-10 text-center">
                no activity for {name} yet
              </div>
            )}
          </section>

          {/* BREAKDOWN */}
          <section className="px-4 sm:px-8 pt-7 pb-7 border-t border-hair">
            <h2 className="text-[10px] uppercase tracking-label text-muted mb-4">token breakdown</h2>
            <RevealOnView className="flex flex-col gap-3">
              {breakdown.map((b) => (
                <div key={b.label} className="grid grid-cols-[6rem_1fr_4rem] items-center gap-4">
                  <span className="text-[11px] text-muted">{b.label}</span>
                  <div className="track">
                    <i style={{ width: `${Math.round((b.v / tmax) * 100)}%`, background: b.color }} />
                  </div>
                  <span className="font-mono text-[12px] text-ink tabular-nums text-right">
                    {fmtTokens(b.v)}
                  </span>
                </div>
              ))}
            </RevealOnView>
          </section>

          {/* SESSION HISTORY */}
          <section className="px-4 sm:px-8 pt-7 pb-7 border-t border-hair">
            <h2 className="text-[10px] uppercase tracking-label text-muted mb-4">
              session history
            </h2>
            <SessionList sessions={sessions} demoArrival={demoArrival} />
          </section>
        </div>

        <footer className="pb-10 text-[11px] text-faint">{name} · cost is an estimate</footer>
      </main>
    </>
  );
}

function Annotation({ label, value }: { label: string; value: string }) {
  return (
    <li className="flex items-baseline gap-2">
      <span className="h-1 w-1 rounded-full bg-line-strong shrink-0 translate-y-[-2px]" />
      <span className="text-[11px] text-muted">{label}</span>
      <span className="text-[13px] text-ink tabular-nums font-mono">{value}</span>
    </li>
  );
}
