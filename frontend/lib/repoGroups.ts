// Pure helpers for repo grouping (#224 / #229). No imports, so `node --test`
// can load this file directly (npm test).

export type RepoGroup = { group: string; members: string[] };

/**
 * Turn a dashboard selection into one POST /v1/repo-groups body.
 *
 * A picked row may already be a group. The API refuses a group name as a
 * member (that would chain groups), so a picked group contributes its members
 * instead. Without a typed name, the merge keeps the first picked group's name
 * (so merging a repo into an existing group extends it), else the first
 * picked repo's.
 */
export function planMerge(
  picked: string[],
  groups: RepoGroup[],
  typedName: string,
): { group: string; repos: string[] } | null {
  const byName = new Map(groups.map((g) => [g.group, g.members]));
  const group =
    typedName.trim() || picked.find((p) => byName.has(p)) || picked[0] || "";
  if (!group) return null;

  const repos: string[] = [];
  for (const p of picked) {
    for (const r of byName.get(p) ?? [p]) {
      if (r !== group && !repos.includes(r)) repos.push(r);
    }
  }
  return repos.length > 0 ? { group, repos } : null;
}

/** Group lookup by display name. */
export function groupOf(groups: RepoGroup[], name: string): RepoGroup | undefined {
  return groups.find((g) => g.group === name);
}

/** The group a raw repo was merged into, if any. */
export function parentGroup(groups: RepoGroup[], repo: string): RepoGroup | undefined {
  return groups.find((g) => g.group !== repo && g.members.includes(repo));
}

/** Search matches a row by its name or, for a group, any member's name. */
export function matchesRepoQuery(name: string, members: string[] | undefined, q: string): boolean {
  const needle = q.trim().toLowerCase();
  if (!needle) return true;
  return [name, ...(members ?? [])].some((n) => n.toLowerCase().includes(needle));
}

/**
 * Fixed sentence per failure. Never the server's or a library's text
 * (CLAUDE.md invariant 5).
 */
export function groupErrorMessage(status: number, action: "merge" | "unmerge"): string {
  switch (status) {
    case 400:
      return "Names can't be empty, contain slashes or be longer than 100 characters.";
    case 401:
      return "Your session has expired. Sign in again.";
    case 404:
      return "That group no longer exists. Refresh the page.";
    case 409:
      return "One of these repos already belongs to another group. Remove it from that group first.";
    default:
      return action === "merge"
        ? "Couldn't merge right now. Try again."
        : "Couldn't unmerge right now. Try again.";
  }
}
