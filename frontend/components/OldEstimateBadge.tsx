// Marks a session counted by a CLI before #344 and not imported again since.
export default function OldEstimateBadge() {
  return (
    <span
      className="text-2xs uppercase tracking-label text-muted border border-warn rounded-btn px-1.5 py-0.5 shrink-0"
      title="counted by an older CLI: some responses counted more than once, subagents left out"
    >
      old estimate
    </span>
  );
}
