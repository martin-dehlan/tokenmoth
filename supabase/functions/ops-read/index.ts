// Read-only ops views and checks by name for sessions. The caller sends a name, never SQL.
// Set up and guards: skills supabase-app-backend, references/readonly-queries.md.
// Checks: backend/migrations/0017_deletion_check.sql. Views: 0018_usage_summary.sql.
// Caller: scripts/ops_read.sh.
import postgres from "https://deno.land/x/postgresjs@v3.4.5/mod.js";

const VIEWS = new Set(["usage_summary"]); // one name per view in the ops schema
// One entry per check function in ops: its name and the shape of its argument.
const CHECKS = new Map([
  ["account_exists", /^[0-9a-f]{64}$/], // sha256 of the trimmed, lower-case e-mail
  ["user_rows", /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/], // a Supabase auth user id
]);
const sql = postgres(Deno.env.get("SUPABASE_DB_URL")!, { max: 1, prepare: false, idle_timeout: 20 });

async function sha(s: string) {
  return new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(s)));
}
async function keyOk(given: string | null) {
  const want = Deno.env.get("OPS_READ_KEY");
  if (!want || want.length < 32 || !given) return false;
  const [a, b] = await Promise.all([sha(given), sha(want)]);
  let d = 0;
  for (let i = 0; i < a.length; i++) d |= a[i] ^ b[i];
  return d === 0;
}

Deno.serve(async (req) => {
  if (req.method !== "POST") return Response.json({ error: "POST only" }, { status: 405 });
  if (!(await keyOk(req.headers.get("x-ops-key")))) {
    return Response.json({ error: "unauthorized" }, { status: 401 });
  }
  const body = await req.json().catch(() => null);
  if (typeof body?.check === "string") return await check(body.check, body.arg);
  const view = body?.view;
  const limit = Math.min(Math.max(Math.trunc(Number(body?.limit)) || 100, 1), 1000);
  if (typeof view !== "string" || !VIEWS.has(view)) {
    return Response.json({ error: "unknown view", views: [...VIEWS] }, { status: 404 });
  }
  try {
    const rows = await sql.begin("read only", async (tx) => {
      await tx`set local statement_timeout = '15s'`;
      return await tx`select * from ${tx("ops")}.${tx(view)} limit ${limit}`;
    });
    return Response.json({ view, rows });
  } catch (e) {
    console.error("ops-read", view, (e as { code?: string }).code); // SQLSTATE only: no row values
    return Response.json({ error: "query failed" }, { status: 500 });
  }
});

async function check(name: string, arg: unknown) {
  const shape = CHECKS.get(name);
  if (!shape) return Response.json({ error: "unknown check", checks: [...CHECKS.keys()] }, { status: 404 });
  if (typeof arg !== "string" || !shape.test(arg)) return Response.json({ error: "bad argument" }, { status: 400 });
  try {
    const [row] = await sql.begin("read only", async (tx) => {
      await tx`set local statement_timeout = '15s'`;
      await tx`set local role ops_read`; // defence in depth: the fixed query and the grant guard it
      return await tx`select ${tx("ops")}.${tx(name)}(${arg}::text) as result`;
    });
    return Response.json({ check: name, result: row.result });
  } catch (e) {
    console.error("ops-read", name, (e as { code?: string }).code);
    return Response.json({ error: "query failed" }, { status: 500 });
  }
}
