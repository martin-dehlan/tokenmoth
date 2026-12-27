#!/usr/bin/env node
// Writes frontend/.env.e2e.local (git-ignored, mode 600) for the local e2e
// stack from `supabase status` of the project in e2e/supabase. The keys are the
// local stack's own throwaway keys; nothing here reaches a hosted project.
// Prints names only, never values.
import { execSync } from "node:child_process";
import { chmodSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
// Through the shell, as npm runs e2e:stack: on Windows the CLI can be npm's
// supabase.cmd, which Node does not start directly (#382). The command is a
// constant, so no path needs quoting.
let out;
try {
  out = execSync("supabase status -o env --workdir e2e", {
    cwd: join(here, ".."),
    encoding: "utf8",
    stdio: ["ignore", "pipe", "ignore"],
  });
} catch {
  console.error("e2e:keys: `supabase status` failed; is the supabase CLI on PATH and the stack running (`npm run e2e:stack`)?");
  process.exit(1);
}
const s = Object.fromEntries(
  out
    .split(/\r?\n/)
    .map((l) => l.match(/^([A-Z_]+)="?(.*?)"?$/))
    .filter(Boolean)
    .map((m) => [m[1], m[2]]),
);
// Newer CLIs print PUBLISHABLE_KEY / SECRET_KEY; older ones only the legacy
// ANON_KEY / SERVICE_ROLE_KEY, which the local stack accepts in the same places.
s.PUBLISHABLE_KEY ||= s.ANON_KEY;
s.SECRET_KEY ||= s.SERVICE_ROLE_KEY;
for (const k of ["API_URL", "PUBLISHABLE_KEY", "SECRET_KEY", "DB_URL", "JWT_SECRET"]) {
  if (!s[k]) {
    console.error(`e2e:keys: supabase status has no ${k}; run \`npm run e2e:stack\` first`);
    process.exit(1);
  }
}
const vars = {
  E2E_SUPABASE_URL: s.API_URL,
  E2E_SUPABASE_PUBLISHABLE_KEY: s.PUBLISHABLE_KEY,
  E2E_SUPABASE_SECRET_KEY: s.SECRET_KEY,
  E2E_SUPABASE_JWT_SECRET: s.JWT_SECRET,
  E2E_DATABASE_URL: s.DB_URL,
  E2E_API_URL: "http://127.0.0.1:18080",
};
const file = join(here, "..", ".env.e2e.local");
writeFileSync(
  file,
  "# Local e2e stack (npm run e2e:keys). Throwaway keys of the local Supabase.\n" +
    Object.entries(vars).map(([k, v]) => `${k}=${v}`).join("\n") +
    "\n",
  { mode: 0o600 },
);
chmodSync(file, 0o600);
console.log(`e2e:keys: wrote ${Object.keys(vars).join(", ")} to .env.e2e.local`);
