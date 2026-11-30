// Run with `npm test` (Node 22.18+ / 24 loads the .ts module natively).
import { test } from "node:test";
import assert from "node:assert/strict";
import {
  planMerge,
  parentGroup,
  groupOf,
  matchesRepoQuery,
  groupErrorMessage,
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

test("planMerge: a picked group contributes members, never its own name", () => {
  const plan = planMerge(["tokenmoth", "x"], groups, "renamed");
  assert.deepEqual(plan, { group: "renamed", repos: ["TokenMoth", "token-moth", "x"] });
  assert.ok(!plan.repos.includes("tokenmoth"));
});

test("planMerge: two groups merge into one, deduped", () => {
  const two = [...groups, { group: "g2", members: ["token-moth", "y"] }];
  assert.deepEqual(planMerge(["tokenmoth", "g2"], two, ""), {
    group: "tokenmoth",
    repos: ["TokenMoth", "token-moth", "y"],
  });
});

test("planMerge: nothing to merge returns null", () => {
  assert.equal(planMerge([], [], ""), null);
  assert.equal(planMerge(["a"], [], "a"), null);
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
