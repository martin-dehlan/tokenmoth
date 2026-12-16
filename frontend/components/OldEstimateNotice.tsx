import BackfillCommand from "@/components/BackfillCommand";
import { publicEnv } from "@/lib/env.public";

// Shown while the window holds sessions an older CLI counted (#344): says what is
// off and hands over the command that counts them again.
export default function OldEstimateNotice({ sessions }: { sessions: number }) {
  const one = sessions === 1;
  return (
    <section
      aria-label="old estimates"
      className="mt-5 rounded-surface border border-line bg-surface px-4 sm:px-8 py-4 text-ui text-muted leading-relaxed"
    >
      <p>
        <span className="font-medium text-ink">
          {sessions} {one ? "session is an old estimate" : "sessions are old estimates"}.
        </span>{" "}
        An older version of the CLI counted some responses more than once and left subagents out,
        so totals that include {one ? "it" : "them"} are not exact.
      </p>
      <details className="mt-2">
        <summary className="cursor-pointer text-ink">Count again from your transcripts</summary>
        <p className="mt-3">
          This updates the CLI and its hooks, then imports your history again. When it asks for a
          key, press Enter to keep the saved one.
        </p>
        <div className="mt-3">
          <BackfillCommand apiUrl={publicEnv.apiUrl} updateFirst />
        </div>
        <p className="mt-3 text-faint">
          Each session is replaced, never added twice. Sessions whose transcript is no longer on
          your machine cannot be counted again and stay marked.
        </p>
      </details>
    </section>
  );
}
