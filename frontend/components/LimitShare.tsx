import RevealOnView from "./RevealOnView";
import CommandLine from "./CommandLine";
import { publicEnv } from "@/lib/env.public";
import { fmtShare } from "@/lib/format";
import { limitsCommand } from "@/lib/install";
import { limitParts, limitReset } from "@/lib/limits";
import type { Limits, LimitWindow } from "@/lib/types";

// How much of the weekly and the 5-hour limit each repo used (#346). Opt-in: the
// numbers exist only while `tokenmoth limits` is on. `limits` null = not loaded.
export default function LimitShare({
  limits,
  tz,
}: {
  limits: Limits | null;
  tz: string;
}) {
  if (!limits) {
    return (
      <p className="text-ui text-muted">
        Your limits couldn&apos;t be loaded. Reload the page to try again.
      </p>
    );
  }
  if (!limits.on) {
    return (
      <div className="max-w-xl">
        <p className="text-ui text-muted leading-relaxed">
          Not turned on. See which repo used up your week: Claude Code shows your limits to its
          status line, and this command adds TokenMoth there. A status line you already have keeps
          working.
        </p>
        <div className="mt-3">
          <CommandLine command={limitsCommand(publicEnv.apiUrl)} />
        </div>
        <p className="mt-3 text-2xs text-faint leading-relaxed">
          Needs a Claude subscription and the API key from setup. <DataLink />
        </p>
      </div>
    );
  }
  if (!limits.sevenDay && !limits.fiveHour) {
    return (
      <p className="max-w-xl text-ui text-muted leading-relaxed">
        Turned on, no numbers yet. They arrive with Claude Code&apos;s next response, and only with a
        Claude subscription: an API key has no weekly limit.
      </p>
    );
  }
  return (
    <>
      <div className="flex flex-col gap-7">
        {limits.sevenDay && <Window label="weekly limit" window={limits.sevenDay} tz={tz} />}
        {limits.fiveHour && <Window label="5-hour limit" window={limits.fiveHour} tz={tz} />}
      </div>
      <p className="mt-5 text-2xs text-faint leading-relaxed">
        The split per repo is an estimate. Your limits also count use outside Claude Code, such as
        claude.ai, and that can land on the repo you had open. &ldquo;No repo known&rdquo; is what
        was used before a session&apos;s first reading. <DataLink />
      </p>
    </>
  );
}

function DataLink() {
  return (
    <a href="/data#limits" className="underline hover:text-ink">
      What is sent and how to turn it off
    </a>
  );
}

function Window({ label, window, tz }: { label: string; window: LimitWindow; tz: string }) {
  const parts = limitParts(window);
  return (
    <RevealOnView>
      <div className="flex flex-wrap items-baseline justify-between gap-x-4 gap-y-1 mb-2.5">
        <h3 className="text-ui text-ink">
          {label}{" "}
          <span className="font-mono tabular-nums">{fmtShare(window.usedPct, 100)} used</span>
        </h3>
        <span className="text-2xs text-faint tabular-nums">{limitReset(window.resetsAt, tz)}</span>
      </div>
      {/* The whole track is the limit; the empty rest is what is left of it. */}
      <div
        data-bar
        aria-hidden
        className="flex h-2.5 rounded-btn overflow-hidden border border-line shadow-track bg-surface"
      >
        {parts.map((p) => (
          <i
            key={p.name}
            className="h-full min-w-0.5"
            style={{ width: `${p.pct}%`, background: p.color }} // ui-rules-ok: data color
            title={`${p.name} · ${fmtShare(p.pct, 100)}`}
          />
        ))}
      </div>
      <ul className="flex flex-wrap gap-x-6 gap-y-2 mt-3.5">
        {parts.map((p) => (
          <li key={p.name} className="flex items-baseline gap-2 min-w-0" title={p.detail ?? p.name}>
            <i
              aria-hidden
              className="h-1.5 w-1.5 rounded-full shrink-0"
              style={{ background: p.color }} // ui-rules-ok: data color
            />
            <span className="font-mono text-ui text-ink truncate">{p.name}</span>
            <span className="font-mono text-ui text-muted tabular-nums">{fmtShare(p.pct, 100)}</span>
          </li>
        ))}
      </ul>
    </RevealOnView>
  );
}

/** Shaped like the two windows, while the section streams in. */
export function LimitShareSkeleton() {
  return (
    <div data-skeleton aria-hidden className="flex flex-col gap-7 animate-pulse">
      {[0, 1].map((i) => (
        <div key={i}>
          <div className="h-3 w-40 bg-hair rounded mb-3" />
          <div className="h-2.5 bg-hair rounded mb-3.5" />
          <div className="h-3 w-56 bg-hair rounded" />
        </div>
      ))}
    </div>
  );
}
