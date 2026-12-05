// Repo group mutations from the browser. They hit the same-origin route
// handlers (cookie auth), so no token and no server module is needed here.

import { UserFacingError } from "./fetchError";
import { groupErrorMessage } from "./repoGroups";

// Both throw a fixed, user-facing sentence on failure (never the server's text).
export async function mergeRepoGroup(group: string, repos: string[]): Promise<void> {
  const res = await fetch(`/api/repo-groups`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ group, repos }),
    redirect: "manual",
  });
  if (!res.ok) throw new UserFacingError(groupErrorMessage(mutationStatus(res), "merge"));
}

export async function unmergeRepoGroup(group: string, member?: string): Promise<void> {
  const qs = member ? `?member=${encodeURIComponent(member)}` : "";
  const res = await fetch(`/api/repo-groups/${encodeURIComponent(group)}${qs}`, {
    method: "DELETE",
    redirect: "manual",
  });
  if (!res.ok) throw new UserFacingError(groupErrorMessage(mutationStatus(res), "unmerge"));
}

// Without a session, middleware answers a mutation with a redirect to /login.
// Followed, that redirect ends in a 200 HTML page and the UI would report a
// merge that never happened, so mutations don't follow it and count it as 401.
function mutationStatus(res: Response): number {
  return res.type === "opaqueredirect" ? 401 : res.status;
}
