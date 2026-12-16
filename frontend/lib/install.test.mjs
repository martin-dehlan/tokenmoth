// Run with `npm test`.
import { test } from "node:test";
import assert from "node:assert/strict";
import { recountCommand } from "./install.ts";

test("recountCommand: updates the hooks first, then imports, on one line", () => {
  assert.equal(
    recountCommand("https://api.example"),
    "npx -y tokenmoth@latest setup --api-url https://api.example && " +
      "npx -y tokenmoth@latest backfill --api-url https://api.example",
  );
});
