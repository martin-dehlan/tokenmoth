"use client";

import { useEffect, useRef, useState, useTransition } from "react";
import { useRouter } from "next/navigation";
import { mergeRepoGroup } from "@/lib/groupMutations";
import { shownMessage } from "@/lib/fetchError";
import { addDismissed, DISMISSED_KEY, foldedRepos, parseDismissed, suggestionId } from "@/lib/repoGroups";
import type { GroupSuggestion } from "@/lib/types";

const COLLAPSED = 3;

/** null when storage is blocked: dismissing then lasts until the next load. */
function readDismissed(): string[] | null {
  try {
    return parseDismissed(localStorage.getItem(DISMISSED_KEY));
  } catch {
    return null;
  }
}

// Repos that look like one project under different folder names (#230). Each
// merge needs its own click; "dismiss" is remembered in this browser only.
// `returnFocusId` is an element outside the card that takes the focus when the
// last suggestion goes and the card with it.
export default function SuggestedMerges({
  suggestions,
  returnFocusId,
}: {
  suggestions: GroupSuggestion[];
  returnFocusId: string;
}) {
  const router = useRouter();
  // null until localStorage is read, so a dismissed suggestion never flashes.
  const [dismissed, setDismissed] = useState<string[] | null>(null);
  const [expanded, setExpanded] = useState(false);
  const [busy, setBusy] = useState<string | null>(null);
  const [refreshing, startRefresh] = useTransition();
  const [err, setErr] = useState<string | null>(null);
  const heading = useRef<HTMLHeadingElement>(null);

  useEffect(() => setDismissed(readDismissed() ?? []), []);

  if (!dismissed) return null;
  const open = suggestions.filter((s) => !dismissed.includes(suggestionId(s)));
  if (open.length === 0) return null;
  const visible = expanded ? open : open.slice(0, COLLAPSED);
  const pending = busy !== null || refreshing;

  // The pressed button goes away with its row; without this, the focus would
  // fall back to the top of the page. Someone who moved on keeps their focus.
  function moveFocus() {
    const at = document.activeElement;
    if (at && at !== document.body && !heading.current?.parentElement?.contains(at)) return;
    if (open.length > 1) heading.current?.focus();
    else document.getElementById(returnFocusId)?.focus();
  }

  function dismiss(id: string) {
    // Read again: another tab may have dismissed something since.
    const next = addDismissed(readDismissed() ?? dismissed ?? [], id);
    setDismissed(next);
    setErr(null);
    try {
      localStorage.setItem(DISMISSED_KEY, JSON.stringify(next));
    } catch {
      /* storage blocked */
    }
    moveFocus();
  }

  async function merge(s: GroupSuggestion) {
    setBusy(suggestionId(s));
    setErr(null);
    try {
      await mergeRepoGroup(s.group, s.members);
      moveFocus();
      startRefresh(() => router.refresh()); // the fresh data no longer holds this suggestion
    } catch (e) {
      setErr(shownMessage(e, "Couldn't merge right now. Try again."));
    } finally {
      setBusy(null);
    }
  }

  return (
    <section
      aria-labelledby="suggested-merges"
      // ph-no-capture: button labels here hold repo names; keep them out of click analytics.
      className="ph-no-capture mt-4 rounded-btn border border-line bg-surface px-3 py-3"
    >
      <h3
        id="suggested-merges"
        ref={heading}
        tabIndex={-1}
        className="text-2xs uppercase tracking-label text-muted focus:outline-none"
      >
        suggested merges
      </h3>
      <p className="mt-1 text-ui text-faint">These may be the same project. Nothing is merged until you choose.</p>
      <ul className="mt-2 divide-y divide-hair">
        {visible.map((s) => {
          const id = suggestionId(s);
          const names = foldedRepos(s).join(", ");
          return (
            <li key={id} className="flex flex-wrap items-center gap-x-3 gap-y-2 py-2">
              <div className="min-w-0 flex-1 basis-48">
                <div className="break-words text-ui text-muted">
                  <span className="font-mono text-ink">{names}</span> into{" "}
                  <span className="font-mono text-ink">{s.group}</span>
                </div>
                <div className="text-2xs text-faint">{s.reason}</div>
              </div>
              <div className="flex gap-2">
                <button
                  type="button"
                  onClick={() => merge(s)}
                  disabled={pending}
                  aria-busy={busy === id}
                  aria-label={`merge ${names} into ${s.group}`}
                  className="btn text-accent hover:text-ink disabled:opacity-40"
                >
                  {busy === id ? "merging…" : "merge"}
                </button>
                <button
                  type="button"
                  onClick={() => dismiss(id)}
                  disabled={pending}
                  aria-label={`dismiss the suggestion for ${s.group}`}
                  className="btn text-muted hover:text-ink disabled:opacity-40"
                >
                  dismiss
                </button>
              </div>
            </li>
          );
        })}
      </ul>
      {open.length > COLLAPSED && (
        <button
          type="button"
          onClick={() => setExpanded((v) => !v)}
          aria-expanded={expanded}
          className="mt-1 text-2xs tracking-label text-muted hover:text-ink transition-colors rounded-btn focus-visible:outline focus-visible:outline-2 focus-visible:outline-accent"
        >
          {expanded ? "show less" : `show ${open.length - COLLAPSED} more`}
        </button>
      )}
      {err && (
        <div role="alert" className="mt-2 text-ui text-warn">
          {err}
        </div>
      )}
    </section>
  );
}
