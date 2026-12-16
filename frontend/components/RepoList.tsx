"use client";

import { useState, useTransition } from "react";
import Link from "next/link";
import { useRouter } from "next/navigation";
import RepoBreaker from "./RepoBreaker";
import RevealOnView from "./RevealOnView";
import { INSTRUMENT_COLORS } from "@/lib/format";
import { mergeRepoGroup } from "@/lib/groupMutations";
import type { RepoUsage, RepoGroup } from "@/lib/types";
import { shownMessage } from "@/lib/fetchError";
import { planMerge, groupOf, matchesRepoQuery, MAX_MERGE_REPOS } from "@/lib/repoGroups";

type Sort = "tokens" | "sessions" | "recent";

const COLLAPSED = 5;

export default function RepoList({
  repos,
  groups = [],
  suggestions,
}: {
  repos: RepoUsage[];
  groups?: RepoGroup[];
  /** The "suggested merges" card, hidden while picking repos by hand. */
  suggestions?: React.ReactNode;
}) {
  const router = useRouter();
  const [q, setQ] = useState("");
  const [sort, setSort] = useState<Sort>("tokens");
  const [expanded, setExpanded] = useState(false);

  // Merge mode: pick ≥2 repos → fold them into one display group (#224).
  const [selecting, setSelecting] = useState(false);
  const [picked, setPicked] = useState<Set<string>>(new Set());
  const [groupName, setGroupName] = useState("");
  const [busy, setBusy] = useState(false);
  const [refreshing, startRefresh] = useTransition();
  const [err, setErr] = useState<string | null>(null);
  // Grouped rows whose member list is open.
  const [open, setOpen] = useState<Set<string>>(new Set());

  const max = Math.max(1, ...repos.map((r) => r.totalTokens));
  // Search also matches the members of a grouped row (find `token-moth` inside `tokenmoth`).
  const filtered = repos.filter((r) => matchesRepoQuery(r.repo, groupOf(groups, r.repo)?.members, q));
  const sorted = [...filtered].sort((a, b) => {
    if (sort === "sessions") return b.sessions - a.sessions;
    if (sort === "recent") return a.lastActive < b.lastActive ? 1 : -1;
    return b.totalTokens - a.totalTokens;
  });
  // Show the top N by default; the long tail expands on demand (lean list).
  // While picking repos to merge, every row is selectable.
  const visible = expanded || selecting ? sorted : sorted.slice(0, COLLAPSED);
  const hidden = sorted.length - visible.length;

  function toggleOpen(repo: string) {
    setOpen((prev) => {
      const next = new Set(prev);
      if (next.has(repo)) next.delete(repo);
      else next.add(repo);
      return next;
    });
  }

  function toggle(repo: string) {
    setPicked((prev) => {
      const next = new Set(prev);
      if (next.has(repo)) next.delete(repo);
      else if (next.size < MAX_MERGE_REPOS) next.add(repo);
      return next;
    });
  }

  function resetMerge() {
    setSelecting(false);
    setPicked(new Set());
    setGroupName("");
    setErr(null);
  }

  async function doMerge() {
    // A picked row that is already a group contributes its members (the API
    // refuses a group name as a member).
    const plan =
      picked.size >= 2 ? planMerge([...picked], groups, groupName) : { error: "Pick at least two repos to merge." };
    if ("error" in plan) {
      setErr(plan.error);
      return;
    }
    setBusy(true);
    setErr(null);
    try {
      await mergeRepoGroup(plan.group, plan.repos);
      resetMerge();
      startRefresh(() => router.refresh()); // re-fetch SSR data → folded rows appear
    } catch (e) {
      setErr(shownMessage(e, "Couldn't merge right now. Try again."));
    } finally {
      setBusy(false);
    }
  }

  return (
    <>
      <div className="flex flex-wrap items-center gap-2 mb-3">
        <input
          value={q}
          onChange={(e) => setQ(e.target.value)}
          placeholder="filter repos…"
          className="border border-line rounded-btn px-3 py-1.5 text-[16px] sm:text-[12px] shadow-btn focus:outline-none focus:border-accent bg-surface min-w-[8rem]"
        />
        <select
          value={sort}
          onChange={(e) => setSort(e.target.value as Sort)}
          className="btn text-muted"
        >
          <option value="tokens">sort: tokens</option>
          <option value="sessions">sort: sessions</option>
          <option value="recent">sort: recent</option>
        </select>
        <button
          type="button"
          onClick={() => (selecting ? resetMerge() : setSelecting(true))}
          className="btn text-muted hover:text-ink"
          title="merge repos that are the same project under different folder names"
        >
          {selecting ? "cancel" : "merge…"}
        </button>
        <span className="text-[10px] tracking-label text-faint ml-auto">
          showing {visible.length} of {repos.length}
        </span>
      </div>

      {selecting && (
        <div className="mb-3 flex flex-wrap items-center gap-2 rounded-btn border border-line bg-surface px-3 py-2">
          <span className="text-[11px] text-muted">
            {picked.size === 0
              ? "select repos to merge into one group"
              : `${picked.size} selected`}
          </span>
          <input
            value={groupName}
            onChange={(e) => setGroupName(e.target.value)}
            placeholder="group name (optional)"
            aria-label="group name"
            className="border border-line rounded-btn px-2 py-1 text-[12px] bg-surface focus:outline-none focus:border-accent ml-auto min-w-[10rem]"
          />
          <button
            type="button"
            onClick={doMerge}
            disabled={busy || refreshing || picked.size < 2}
            aria-busy={busy || refreshing}
            className="btn text-accent hover:text-ink disabled:opacity-40"
          >
            {busy || refreshing ? "merging…" : "merge"}
          </button>
        </div>
      )}
      {err && (
        <div role="alert" className="mb-3 text-ui text-warn">
          {err}
        </div>
      )}

      {sorted.length === 0 ? (
        <div className="text-[12px] text-faint py-6 text-center">no repos match “{q}”.</div>
      ) : (
        <>
          <RevealOnView className="divide-y divide-hair">
            {visible.map((r, i) =>
              selecting ? (
                <label
                  key={r.repo}
                  className="flex items-center gap-3 cursor-pointer pl-1"
                >
                  <input
                    type="checkbox"
                    checked={picked.has(r.repo)}
                    onChange={() => toggle(r.repo)}
                    className="shrink-0 accent-[var(--accent)]"
                  />
                  <span className="flex-1 min-w-0 pointer-events-none">
                    <RepoBreaker
                      repo={r}
                      max={max}
                      color={INSTRUMENT_COLORS[i % INSTRUMENT_COLORS.length]}
                      groupSize={groupOf(groups, r.repo)?.members.length}
                    />
                  </span>
                </label>
              ) : (
                <GroupedRow
                  key={r.repo}
                  members={groupOf(groups, r.repo)?.members}
                  open={open.has(r.repo)}
                  onToggle={() => toggleOpen(r.repo)}
                >
                  <RepoBreaker
                    repo={r}
                    max={max}
                    color={INSTRUMENT_COLORS[i % INSTRUMENT_COLORS.length]}
                    groupSize={groupOf(groups, r.repo)?.members.length}
                  />
                </GroupedRow>
              ),
            )}
          </RevealOnView>
          {(hidden > 0 || expanded) && sorted.length > COLLAPSED && (
            <button
              type="button"
              onClick={() => setExpanded((v) => !v)}
              className="mt-3 w-full text-[10px] uppercase tracking-label text-muted hover:text-ink border-t border-hair pt-3 transition-colors"
            >
              {expanded ? "show less" : "show more"}
            </button>
          )}
        </>
      )}
      {/* Below the list: the card loads late and must not push rows away under the pointer. */}
      {!selecting && suggestions}
    </>
  );
}

// A repo row; when the row is a group, a small disclosure under it lists the
// member repos, each linking to its own drill-down page.
function GroupedRow({
  members,
  open,
  onToggle,
  children,
}: {
  members?: string[];
  open: boolean;
  onToggle: () => void;
  children: React.ReactNode;
}) {
  if (!members) return <>{children}</>;
  return (
    <div>
      {children}
      <div className="pb-2 -mt-1">
        <button
          type="button"
          onClick={onToggle}
          aria-expanded={open}
          className="text-2xs tracking-label text-faint hover:text-ink transition-colors rounded-btn focus-visible:outline focus-visible:outline-2 focus-visible:outline-accent"
        >
          {open ? "hide" : "show"} {members.length} merged repo{members.length === 1 ? "" : "s"}
        </button>
        {open && (
          <ul className="mt-1.5 flex flex-wrap gap-1.5">
            {members.map((m) => (
              <li key={m}>
                <Link
                  href={`/repo/${encodeURIComponent(m)}`}
                  className="font-mono text-ui text-muted hover:text-ink border border-hair rounded-btn px-2 py-0.5"
                >
                  {m}
                </Link>
              </li>
            ))}
          </ul>
        )}
      </div>
    </div>
  );
}
