// Pure helpers for repo grouping (#224 / #229). No imports, so `node --test`
// can load this file directly (npm test).

export type RepoGroup = { group: string; members: string[] };

/** A likely group the API proposes (#230). Never applied without a click. */
export type GroupSuggestion = { group: string; members: string[]; reason: string };

/** The repos a suggestion folds in, without the one the group is named after. */
export function foldedRepos(s: GroupSuggestion): string[] {
  return s.members.filter((m) => m !== s.group);
}

/**
 * Identity of a suggestion for "dismiss": the set of names it covers, so a
 * dismissed suggestion comes back when another spelling turns up, but not when
 * the most used spelling (which names the group) changes. Names hold no slash
 * (the API refuses them), so it is a safe separator.
 */
export function suggestionId(s: GroupSuggestion): string {
  return [...new Set([s.group, ...s.members])].sort().join("/");
}

/** localStorage key of the dismissed ids; cleared when the account is deleted. */
export const DISMISSED_KEY = "tm_dismissed_merges";
const MAX_DISMISSED = 200;

/**
 * Adds an id, dropping the oldest past the cap. Ids that are not suggested now
 * stay: they may belong to another account used in this browser.
 */
export function addDismissed(ids: string[], id: string): string[] {
  return [...ids.filter((d) => d !== id), id].slice(-MAX_DISMISSED);
}

/** Dismissed ids from localStorage. Anything unreadable counts as none. */
export function parseDismissed(raw: string | null): string[] {
  try {
    const v: unknown = JSON.parse(raw ?? "[]");
    return Array.isArray(v) ? v.filter((x): x is string => typeof x === "string") : [];
  } catch {
    return [];
  }
}

/** The API's cap on repos per merge request. */
export const MAX_MERGE_REPOS = 100;

export type MergePlan = { group: string; repos: string[] } | { error: string };

/**
 * Turn a dashboard selection into one POST /v1/repo-groups body.
 *
 * A picked row may already be a group. The API refuses a group name as a
 * member (that would chain groups), so a picked group contributes its members
 * instead. That only works while the group keeps its name: a group may fold a
 * raw repo of the same name, which can't be sent as a member, so renaming a
 * picked group (or folding one group into another) would leave that repo
 * behind. Those selections are refused with a sentence instead.
 *
 * Without a typed name, the merge keeps the picked group's name (so a group
 * plus a repo extends the group), else the first picked repo's.
 */
export function planMerge(picked: string[], groups: RepoGroup[], typedName: string): MergePlan {
  const byName = new Map(groups.map((g) => [g.group, g.members]));
  const pickedGroups = picked.filter((p) => byName.has(p));
  const group = typedName.trim() || pickedGroups[0] || picked[0] || "";
  if (pickedGroups.some((g) => g !== group)) {
    return {
      error:
        pickedGroups.length > 1
          ? "Pick at most one existing group per merge. Unmerge the other one first."
          : "To rename a group, unmerge it first, then merge its repos under the new name.",
    };
  }

  const repos: string[] = [];
  for (const p of picked) {
    for (const r of byName.get(p) ?? [p]) {
      if (r !== group && !repos.includes(r)) repos.push(r);
    }
  }
  if (repos.length === 0) return { error: "Pick at least two repos to merge." };
  if (repos.length > MAX_MERGE_REPOS) {
    return { error: `Merge at most ${MAX_MERGE_REPOS} repos at once.` };
  }
  return { group, repos };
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
      return "Names can't be empty, contain slashes or be longer than 100 characters, and one merge takes at most 100 repos.";
    case 401:
      return "Your session has expired. Sign in again.";
    case 404:
      return "That group no longer exists. Refresh the page.";
    case 409:
      return "That name or one of these repos already belongs to another group. Remove it from that group first.";
    default:
      return action === "merge"
        ? "Couldn't merge right now. Try again."
        : "Couldn't unmerge right now. Try again.";
  }
}

/**
 * Statuses that must not carry a body. A Response built with a body (even "")
 * and one of these throws, which is how a successful merge (204) used to reach
 * the browser as a 500. Used by the /api/repo-groups relay.
 */
export function isBodilessStatus(status: number): boolean {
  return status === 101 || status === 204 || status === 205 || status === 304;
}
