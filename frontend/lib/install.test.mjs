// Run with `npm test`.
import { test } from "node:test";
import assert from "node:assert/strict";
import { recountCommands } from "./install.ts";

test("recountCommands: updates the hooks first, then imports", () => {
  assert.deepEqual(recountCommands("https://api.example"), [
    "npx -y tokenmoth@latest setup --api-url https://api.example",
    "npx -y tokenmoth@latest backfill --api-url https://api.example",
  ]);
});
