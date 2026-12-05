// Env for the browser e2e gate. Local stack only for now: the values come from
// frontend/.env.e2e.local, written by `npm run e2e:keys` with the local stack's
// fixed keys. Hosted dev runs arrive with #266 and read their secret key in
// memory, never from a file on disk. Never from a spec.
//
// The gate signs in by minting sessions with the Supabase admin API, so it
// runs only against hosts it knows are not production: `assertAllowedTarget`
// refuses to start unless every URL is on the allow list (web-release,
// references/e2e-oauth-signin.md).
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";

const ROOT = join(__dirname, "..");

function loadFile(name: string) {
  const p = join(ROOT, name);
  if (!existsSync(p)) return;
  for (const line of readFileSync(p, "utf8").split(/\r?\n/)) {
    const m = line.match(/^\s*([A-Z0-9_]+)\s*=\s*(.*?)\s*$/);
    if (!m || line.trimStart().startsWith("#")) continue;
    const v = m[2].replace(/^(['"])(.*)\1$/, "$2");
    // The shell wins over the file, so one run can point elsewhere.
    if (process.env[m[1]] === undefined) process.env[m[1]] = v;
  }
}
loadFile(".env.e2e");
loadFile(".env.e2e.local");

function need(name: string): string {
  const v = process.env[name];
  if (!v) throw new Error(`e2e: ${name} is not set; run \`npm run e2e:keys\` (see frontend/.env.e2e.example)`);
  return v;
}

/** Local mode: no E2E_BASE_URL, so Playwright builds and starts the app itself. */
export const LOCAL = !process.env.E2E_BASE_URL;
export const BASE_URL = process.env.E2E_BASE_URL || "http://127.0.0.1:3100";

export const env = {
  supabaseUrl: need("E2E_SUPABASE_URL"),
  publishableKey: need("E2E_SUPABASE_PUBLISHABLE_KEY"),
  secretKey: need("E2E_SUPABASE_SECRET_KEY"),
  apiUrl: process.env.E2E_API_URL || "http://127.0.0.1:18080",
  // The local stack's mail catcher ([local_smtp] in e2e/supabase/config.toml).
  mailpitUrl: process.env.E2E_MAILPIT_URL || "http://127.0.0.1:55424",
  // Local stack only: the API's database and the HS256 fallback secret.
  databaseUrl: process.env.E2E_DATABASE_URL ?? "",
  jwtSecret: process.env.E2E_SUPABASE_JWT_SECRET ?? "",
  bypassSecret: process.env.VERCEL_AUTOMATION_BYPASS_SECRET ?? "",
};

// Where the gate may run. Loopback only for now (the local stack); a hosted
// dev project goes into DEV_SUPABASE_REFS once one exists (#266), and its
// preview and API hosts next to it. Anything else, production included, is refused.
const LOOPBACK = new Set(["127.0.0.1", "localhost", "[::1]", "::1"]);
const DEV_SUPABASE_REFS: string[] = [];

const allowedHost = (host: string) =>
  LOOPBACK.has(host) || DEV_SUPABASE_REFS.some((ref) => host === `${ref}.supabase.co`);

export function assertAllowedTarget() {
  const urls = {
    E2E_BASE_URL: BASE_URL,
    E2E_SUPABASE_URL: env.supabaseUrl,
    E2E_API_URL: env.apiUrl,
    E2E_MAILPIT_URL: env.mailpitUrl,
  };
  if (env.databaseUrl) Object.assign(urls, { E2E_DATABASE_URL: env.databaseUrl });
  for (const [name, url] of Object.entries(urls)) {
    const u = new URL(url);
    const host = u.hostname;
    // The API's Postgres driver also reads ?host= / ?hostaddr=, which would
    // route past the hostname; keys.mjs never writes a query string.
    if (name === "E2E_DATABASE_URL" && u.search) {
      throw new Error("e2e: E2E_DATABASE_URL has a query string; the local stack's URL has none");
    }
    if (!allowedHost(host)) {
      throw new Error(`e2e: ${name} points at ${host}, which is not on the e2e allow list (env.ts); the gate runs on the local stack only`);
    }
  }
}

const PROD_VALUE = /tokenmoth\.com|htrizluzxopbizyrfwhg|onrender\.com/i;

/**
 * Local mode: `next build` / `next start` load these files and fill every name
 * the run leaves unset. Refuse a file that names production, and a name the
 * run does not set itself (it would come from the file).
 */
export function assertAppEnvFiles(setByRun: string[]) {
  for (const f of [".env", ".env.local", ".env.production", ".env.production.local"]) {
    const p = join(ROOT, f);
    if (!existsSync(p)) continue;
    for (const line of readFileSync(p, "utf8").split(/\r?\n/)) {
      const m = line.match(/^\s*(?:export\s+)?([A-Za-z0-9_]+)\s*=\s*(.*)$/);
      if (!m || line.trimStart().startsWith("#")) continue;
      if (PROD_VALUE.test(m[2])) throw new Error(`e2e: frontend/${f} sets ${m[1]} to a production value; move it out for local runs`);
      if (!setByRun.includes(m[1])) throw new Error(`e2e: frontend/${f} sets ${m[1]}, which the run does not override; add it to appEnv in playwright.config.ts`);
    }
  }
}

/** The two e2e accounts. Nobody else signs in with them. */
export const ACCOUNTS = {
  a: "e2e-a@tokenmoth.test",
  b: "e2e-b@tokenmoth.test",
} as const;
export type Account = keyof typeof ACCOUNTS;

export const authFile = (a: Account) => join(ROOT, "e2e", ".auth", `${a}.json`);
export const tokenFile = join(ROOT, "e2e", ".auth", "tokens.json");
