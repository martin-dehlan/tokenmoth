// Run with `npm test` (Node 22.18+ / 24 loads the .ts module natively).
import { test } from "node:test";
import assert from "node:assert/strict";
import {
  planMerge,
  parentGroup,
  groupOf,
  matchesRepoQuery,
  groupErrorMessage,
  isBodilessStatus,
  addDismissed,
  foldedRepos,
  suggestionId,
  parseDismissed,
  MAX_MERGE_REPOS,
} from "./repoGroups.ts";

const groups = [{ group: "tokenmoth", members: ["TokenMoth", "token-moth"] }];

test("planMerge: two raw repos, typed name", () => {
  assert.deepEqual(planMerge(["a", "b"], [], "  proj "), { group: "proj", repos: ["a", "b"] });
});

test("planMerge: no name falls back to the first picked repo, which is skipped as a member", () => {
  assert.deepEqual(planMerge(["a", "b"], [], ""), { group: "a", repos: ["b"] });
});

test("planMerge: picking an existing group extends it under its own name", () => {
  assert.deepEqual(planMerge(["other", "tokenmoth"], groups, ""), {
    group: "tokenmoth",
    repos: ["other", "TokenMoth", "token-moth"],
  });
});

test("planMerge: renaming a picked group is refused (its same-named raw repo can't be sent)", () => {
  const plan = planMerge(["tokenmoth", "x"], groups, "renamed");
  assert.ok("error" in plan);
  assert.match(plan.error, /unmerge it first/);
});

test("planMerge: a picked group under its own typed name contributes members, never its name", () => {
  const plan = planMerge(["x", "tokenmoth"], groups, "tokenmoth");
  assert.deepEqual(plan, { group: "tokenmoth", repos: ["x", "TokenMoth", "token-moth"] });
});

test("planMerge: two existing groups in one merge are refused", () => {
  const two = [...groups, { group: "g2", members: ["y"] }];
  assert.ok("error" in planMerge(["tokenmoth", "g2"], two, ""));
});

test("planMerge: nothing to merge or too many repos is an error", () => {
  assert.ok("error" in planMerge([], [], ""));
  assert.ok("error" in planMerge(["a"], [], "a"));
  const many = Array.from({ length: MAX_MERGE_REPOS + 1 }, (_, i) => `r${i}`);
  assert.ok("error" in planMerge(many, [], "g"));
  assert.deepEqual(planMerge(many.slice(0, MAX_MERGE_REPOS), [], "g").repos.length, MAX_MERGE_REPOS);
});

test("isBodilessStatus: 204 relays without a body (the merge-returns-500 bug)", () => {
  for (const s of [204, 205, 304]) assert.ok(isBodilessStatus(s), String(s));
  for (const s of [200, 400, 401, 404, 409, 500]) assert.ok(!isBodilessStatus(s), String(s));
  // The platform rule the relay guards against:
  assert.throws(() => new Response("", { status: 204 }));
  assert.doesNotThrow(() => new Response(null, { status: 204 }));
});

test("groupOf / parentGroup", () => {
  assert.equal(groupOf(groups, "tokenmoth")?.members.length, 2);
  assert.equal(groupOf(groups, "token-moth"), undefined);
  assert.equal(parentGroup(groups, "token-moth")?.group, "tokenmoth");
  assert.equal(parentGroup(groups, "tokenmoth"), undefined);
});

test("matchesRepoQuery searches group members too", () => {
  assert.ok(matchesRepoQuery("tokenmoth", ["token-moth"], "TOKEN-"));
  assert.ok(matchesRepoQuery("other", undefined, ""));
  assert.ok(!matchesRepoQuery("other", undefined, "moth"));
});

test("groupErrorMessage never echoes server text", () => {
  for (const s of [400, 401, 404, 409, 500, 502]) {
    const m = groupErrorMessage(s, "merge");
    assert.ok(m.endsWith("."), m);
    assert.ok(!m.includes(String(s)), m);
  }
  assert.match(groupErrorMessage(500, "unmerge"), /unmerge/);
});

test("foldedRepos: leaves out the repo the group is named after", () => {
  assert.deepEqual(foldedRepos({ group: "a", members: ["a", "A"], reason: "" }), ["A"]);
  assert.deepEqual(foldedRepos({ group: "g", members: ["A"], reason: "" }), ["A"]);
});

test("suggestionId: same for any member order, new when a spelling is added", () => {
  const id = (members) => suggestionId({ group: "a", members, reason: "" });
  assert.equal(id(["a", "A"]), id(["A", "a"]));
  assert.notEqual(id(["a", "A"]), id(["a", "A", "a-"]));
});

test("suggestionId: same when another spelling becomes the most used", () => {
  const members = ["token-moth", "tokenmoth"];
  assert.equal(
    suggestionId({ group: "token-moth", members, reason: "" }),
    suggestionId({ group: "tokenmoth", members, reason: "" }),
  );
});

test("addDismissed: keeps ids of other accounts, no duplicates, capped", () => {
  assert.deepEqual(addDismissed(["other/Other"], "a/A"), ["other/Other", "a/A"]);
  assert.deepEqual(addDismissed(["a/A", "b/B"], "a/A"), ["b/B", "a/A"]);
  const many = Array.from({ length: 200 }, (_, i) => `r${i}`);
  const next = addDismissed(many, "new");
  assert.equal(next.length, 200);
  assert.equal(next[0], "r1");
  assert.equal(next.at(-1), "new");
});

test("parseDismissed: bad or missing storage counts as nothing dismissed", () => {
  assert.deepEqual(parseDismissed(null), []);
  assert.deepEqual(parseDismissed("{oops"), []);
  assert.deepEqual(parseDismissed('{"a":1}'), []);
  assert.deepEqual(parseDismissed('["x",1]'), ["x"]);
});
