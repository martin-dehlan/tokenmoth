"use client";

import { useState, useTransition } from "react";
import Link from "next/link";
import { useRouter } from "next/navigation";
import { unmergeRepoGroup } from "@/lib/groupMutations";
import { shownMessage } from "@/lib/fetchError";

// Shown on a repo detail page when the repo is actually a GROUP (folds ≥1 raw
// repo). Lets the user split the whole group back, or pull one member out (#224).
export default function GroupControls({ group, members }: { group: string; members: string[] }) {
  const router = useRouter();
  const [busy, setBusy] = useState(false);
  const [refreshing, startRefresh] = useTransition();
  const [err, setErr] = useState<string | null>(null);
  const pending = busy || refreshing;

  async function run(action: () => Promise<void>, redirectHome = false) {
    setBusy(true);
    setErr(null);
    try {
      await action();
      // The component stays mounted on refresh; the transition keeps the
      // buttons pending until the new data is in, then frees them.
      startRefresh(() => (redirectHome ? router.push("/") : router.refresh()));
    } catch (e) {
      setErr(shownMessage(e, "Couldn't unmerge right now. Try again."));
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="rounded-btn border border-line bg-surface px-3 py-3">
      <div className="flex flex-wrap items-center gap-2 mb-2">
        <span className="text-[10px] uppercase tracking-label text-faint">
          grouped · {members.length} repo{members.length === 1 ? "" : "s"}
        </span>
        <button
          type="button"
          disabled={pending}
          aria-busy={pending}
          onClick={() => run(() => unmergeRepoGroup(group), true)}
          className="btn text-muted hover:text-ink disabled:opacity-40 ml-auto"
        >
          {pending ? "unmerging…" : "unmerge all"}
        </button>
      </div>
      <ul className="flex flex-wrap gap-1.5">
        {members.map((m) => (
          <li key={m}>
            <button
              type="button"
              disabled={pending}
              onClick={() => run(() => unmergeRepoGroup(group, m))}
              title={`remove ${m} from this group`}
              className="font-mono text-[11px] text-muted hover:text-ink border border-hair rounded-btn px-2 py-0.5 disabled:opacity-40"
            >
              {m} <span className="text-faint">✕</span>
            </button>
          </li>
        ))}
      </ul>
      {err && (
        <div role="alert" className="mt-2 text-ui text-warn">
          {err}
        </div>
      )}
    </div>
  );
}

// Shown on a repo page when this raw repo was merged into a group: says so,
// links to the group, and lets the user pull it back out.
export function MemberOfGroup({ repo, group }: { repo: string; group: string }) {
  const router = useRouter();
  const [busy, setBusy] = useState(false);
  const [refreshing, startRefresh] = useTransition();
  const [err, setErr] = useState<string | null>(null);

  async function remove() {
    setBusy(true);
    setErr(null);
    try {
      await unmergeRepoGroup(group, repo);
      startRefresh(() => router.refresh());
    } catch (e) {
      setErr(shownMessage(e, "Couldn't unmerge right now. Try again."));
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="rounded-btn border border-line bg-surface px-3 py-2.5">
      <div className="flex flex-wrap items-center gap-2">
        <span className="text-ui text-muted">
          merged into{" "}
          <Link href={`/repo/${encodeURIComponent(group)}`} className="font-mono text-ink hover:text-accent">
            {group}
          </Link>{" "}
          · this page shows {repo} alone
        </span>
        <button
          type="button"
          disabled={busy || refreshing}
          aria-busy={busy || refreshing}
          onClick={remove}
          className="btn text-muted hover:text-ink disabled:opacity-40 ml-auto"
        >
          {busy || refreshing ? "removing…" : "remove from group"}
        </button>
      </div>
      {err && (
        <div role="alert" className="mt-2 text-ui text-warn">
          {err}
        </div>
      )}
    </div>
  );
}
