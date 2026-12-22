# TokenMoth — Operations Runbook

How the hosted TokenMoth is deployed, and how to move it to other accounts with no
data loss. Everything is rebuilt from source; the only stateful pieces are the
**Supabase Postgres** (users, api_keys, token_logs, repo_aliases) and the
**runtime environment variables**.

All deploys run from the CLI or API. No platform is connected to the GitHub repo for
auto-deploys.

## What lives where

| Piece | Location | Deploy / portable how |
|---|---|---|
| Schema + data | Supabase Postgres (eu-west-1) | migrations run on API start · `scripts/db-dump.sh` / `db-restore.sh` |
| Auth | Supabase Auth (Google, GitHub) | re-create providers + URL config by hand |
| `ops-read` edge function | Supabase Edge Functions | `supabase functions deploy` (see *Ops read*) |
| API | Render web service (Frankfurt), Docker image from GHCR | `scripts/deploy-api.sh` |
| Dashboard + `get.` host | Vercel (Hobby) | `scripts/deploy-web.sh` |
| CLI binaries | GitHub Releases (`cli-v<version>`) | `.github/workflows/release.yml` |
| npm wrapper | npmjs.com `tokenmoth` | published by `release.yml` |
| DNS | Namecheap | see below |

### DNS (Namecheap)

| Host | Record | Target |
|---|---|---|
| `@` | A | `76.76.21.21` (Vercel) |
| `app` | CNAME | `cname.vercel-dns.com.` |
| `get` | CNAME | `cname.vercel-dns.com.` |
| `api` | CNAME | `<service>.onrender.com` |

`get.tokenmoth.com` only redirects: `/install.sh` and `/install.ps1` go to the scripts
on GitHub, artifact paths go to GitHub Release assets, and every other path goes to
`tokenmoth.com` with a 307 (`frontend/next.config.mjs`). Older npm versions and existing
one-liners keep working that way. Keep `get.` a plain Vercel domain: a domain redirect
in Vercel would replace these rules and break every install.

## Secrets and env

Secrets never enter the repo. Locally they live in two gitignored files at the repo
root:

- `.env`: runtime values, the same ones set on Render (`DATABASE_URL`,
  `SUPABASE_URL`, `SUPABASE_JWT_SECRET`, `SUPABASE_SECRET_KEY`, `TOKENMOTH_ADMIN_TOKEN`,
  `TOKENMOTH_RATE_PER_MIN`, `TOKENMOTH_DB_MAX_CONN`, …)
- `.env.tools`: operator tokens for the deploy scripts (`GITHUB_TOKEN` with
  `write:packages`, `RENDER_API_KEY`, `RENDER_SERVICE_ID`, `VERCEL_TOKEN`, …)

Load both with `set -a; . ./.env.tools; . ./.env; set +a`.

Vercel env (Production): `TOKENMOTH_API_URL`, `NEXT_PUBLIC_TOKENMOTH_API_URL`
(= `https://api.tokenmoth.com`), `NEXT_PUBLIC_SUPABASE_URL`,
`NEXT_PUBLIC_SUPABASE_ANON_KEY`. `NEXT_PUBLIC_*` values are baked in at build time,
so redeploy after changing them.

## Deploy

### API

```sh
scripts/deploy-api.sh
curl https://api.tokenmoth.com/health        # ok
```

The script builds the image for `linux/amd64` (needed on Apple Silicon), pushes it to
`ghcr.io/martin-dehlan/tokenmoth-api:latest` and triggers a Render deploy. Migrations
are embedded in the binary and run at startup, so new `backend/migrations/*.sql` go
live with the deploy. Migrations must stay backward compatible with the running
version (expand first, contract later).

Render Free sleeps after 15 minutes idle; the first request after that takes a cold
start of roughly 30–60 s.

### Dashboard

```sh
scripts/deploy-web.sh
```

It runs `vercel deploy --prod --archive=tgz` from the repo root. `.vercelignore` limits
the upload to `frontend/`, and `--archive=tgz` keeps it to one file. Without that, the
Hobby plan's 5000-files-per-day upload cap runs out fast. The script masks tokens in
the CLI output. It stops when the checkout carries the demo recording code
(`scripts/check_demo_branch.sh`), and it needs `origin/main` fetched for that.

### Ops read (edge function)

`supabase/functions/ops-read` answers fixed, read-only checks for a session, so nobody
needs the database password or a view on `auth` to verify something on prod. Today the
checks are `account_exists` (an e-mail's sha256) and `user_rows` (a Supabase auth user
id), defined in `backend/migrations/0017_deletion_check.sql` and run as the `nologin`
role `ops_read`. Sessions call it only through `scripts/ops_read.sh`.

Is the product used? `bash scripts/ops_read.sh usage_summary` prints one row of totals
(view `ops.usage_summary`, `backend/migrations/0018_usage_summary.sql`): accounts that sent
data and sessions in the last 7 and 30 days, all sessions, accounts and sessions per CLI
version in the last 30 days, accounts with a budget and with repo groups. Two limits: a
session whose CLI did not send its version counts as `unknown`, and a budget of exactly 50
is the column default, so it is not counted. The numbers never go into an issue, PR or
commit (public repo). Accounts count on the day they send, sessions on the day they ended, so
a backfill of old sessions raises the active accounts and not the recent sessions.

After a change to `VIEWS` or `CHECKS` in the function, deploy the API first (it runs the
migration), then the function (step 2 below, the `functions deploy` line).

Set up once, and again when moving projects:

1. Add to `.env.tools`: `OPS_READ_URL=https://<project ref>.supabase.co/functions/v1/ops-read`
   and `OPS_READ_KEY=` the output of `openssl rand -hex 32` (unquoted).
2. Hand the key to the function and deploy it:
   ```sh
   (set -a; . ./.env.tools; set +a
    supabase secrets set --project-ref <project ref> --env-file <(grep '^OPS_READ_KEY=' .env.tools)
    supabase functions deploy ops-read --project-ref <project ref>)
   ```
3. Read it back: `bash scripts/ops_read.sh --check user_rows 00000000-0000-0000-0000-000000000000`
   returns `{"check":"user_rows","result":0}`, not `401`.
4. Allow the script once in `.claude/settings.json` (`"allow": ["Bash(bash scripts/ops_read.sh *)"]`,
   `"deny": ["Edit(scripts/ops_read.sh)", "Write(scripts/ops_read.sh)"]`).

Rotating the key is steps 1 to 3 with a new value. The migration must be live (API
deployed) before a check returns anything other than `query failed`.

To verify an account deletion, run both checks before and after it: `account_exists`
goes from `true` to `false`, `user_rows` from more than 0 to 0 (an in-app deletion
removes the Auth user too since #328). A `false` that was never
seen as `true` proves nothing (wrong hash or project).

### CLI release

1. Bump `backend/crates/cli/Cargo.toml` and `npm/package.json` to the new version,
   then merge to `main`.
2. Tag and dispatch:
   ```sh
   git tag cli-vX.Y.Z && git push origin cli-vX.Y.Z
   gh workflow run release.yml --ref main -f tag=cli-vX.Y.Z
   ```
3. The workflow builds 5 targets, attaches `tokenmoth-<target>.tar.gz` plus `.sha256` to
   the GitHub Release (marked latest), then publishes npm when the repo variable
   `PUBLISH_NPM=true`. That step needs the secret `NPM_TOKEN`, a granular token with
   write access to `tokenmoth`. An `E404` on `PUT registry.npmjs.org/tokenmoth`
   means the token has expired.
4. Check: `npx -y tokenmoth@latest --version`.

## Moving to new accounts

1. **Dump the data:** `scripts/db-dump.sh tokenmoth.sql` (reads `DATABASE_URL`).
2. **New Supabase project.** Note the **session pooler** URL (`:5432`), then restore:
   ```sh
   TOKENMOTH_TARGET_DB_URL='postgresql://…pooler…:5432/postgres' scripts/db-restore.sh tokenmoth.sql
   ```
   Auth: set the Site URL to `https://tokenmoth.com` and the redirect list to
   `https://tokenmoth.com/**` and `http://localhost:3000/**` (local dev), see *One host*
   under Notes (#298). Add the Google and GitHub OAuth apps. Their callback is
   `https://<ref>.supabase.co/auth/v1/callback`. JWTs are ES256, so there is no
   secret to copy: the API reads the new project's JWKS via `SUPABASE_URL`.
3. **API host.** Create an image-backed web service from the GHCR image, set the
   `.env` values as its env, and put the new service id in `RENDER_SERVICE_ID`.
   Any container host works; the image listens on `BIND_ADDR` (default `0.0.0.0:8080`).
4. **Dashboard.** Run `vercel link` at the repo root, set the four env vars above,
   then `scripts/deploy-web.sh`. Add `tokenmoth.com`, `app.` and `get.` as domains.
   Under Domains, set `app.tokenmoth.com` and the project's own `<project>.vercel.app`
   domain to redirect to `tokenmoth.com` (308). Leave `get.` without a redirect (DNS above).
5. **DNS.** Repoint the records in the table above.
6. **Verify**
   ```sh
   curl https://api.tokenmoth.com/health                                   # ok
   curl -o /dev/null -w '%{http_code}' https://api.tokenmoth.com/v1/repos  # 401
   curl -sI https://app.tokenmoth.com/login | grep -iE '^(HTTP|location)'  # 308, https://tokenmoth.com/login
   # Auth config: site_url https://tokenmoth.com, uri_allow_list has https://tokenmoth.com/**
   # (the header comes on stdin, so the token never shows in `ps`)
   curl -s -H @- https://api.supabase.com/v1/projects/<ref>/config/auth \
     <<<"Authorization: Bearer $SUPABASE_ACCESS_TOKEN" | jq '{site_url, uri_allow_list}'
   ```
   Sign in once on `tokenmoth.com` and confirm that data shows and a new session arrives.

## Notes

- **One host:** sign-in works on `tokenmoth.com` (the Site URL) and on
  `localhost:3000`. `app.tokenmoth.com` and the `.vercel.app` domain redirect to
  `tokenmoth.com`; `get.` keeps its own redirects (DNS above). A host that serves the
  app without being on Supabase's redirect list makes Supabase return to the Site
  URL on another host, where the sign-in is never finished, so the visitor has to
  sign in twice (#298). A new host either redirects to `tokenmoth.com` or goes on
  the redirect list first. Preview and deployment URLs are view-only: sign-in there
  falls back to `tokenmoth.com`, and no `*.vercel.app` wildcard goes on the list.
  Redirect-list entries stay `/**` patterns: the browser client adds `sb_flow_id`
  to every callback URL (#299), and an exact entry would then not match, so
  Supabase falls back to the Site URL.
  `https://app.tokenmoth.com/**` stays on the list only for the switch from
  `app.` to the apex (#298, December 2026); a new project never gets it; remove it once nothing links to `app.` any more.
- Use the Supabase **session pooler** (`:5432`). The pooler caps clients at 15, so
  keep `TOKENMOTH_DB_MAX_CONN` small.
- The API connects as the owner of the tables. RLS is on for every app table
  (migration 0016) with no policies, so Supabase's Data API roles (`anon`,
  `authenticated`) can't read or write. Owners bypass RLS. New tables must enable it
  in their own migration.
- With Supabase auth configured (`SUPABASE_URL` or `SUPABASE_JWT_SECRET` set), the API
  refuses a dashboard JWT whose session no longer exists in `auth.sessions` (#294).
  - `DATABASE_URL` must be the database of the same Supabase project as `SUPABASE_URL`;
    otherwise every dashboard request gets 401 `session ended`.
  - The API's role must be able to read that table; the `postgres` role of a Supabase
    project can. Before a cut-over, run as that role:
    `select has_table_privilege('auth.sessions', 'select')` → `t`.
  - Without the grant, the API refuses to start (`cannot read auth.sessions …` in the
    log), and Render keeps the previous instance serving. `/health` still answers `ok`
    from the old instance then, so a deploy counts only once Render shows it **Live**.
- With Supabase auth configured, `DELETE /v1/me` (settings → delete account) deletes the
  account's rows and then its Supabase Auth user through the Auth admin API (#328).
  - It needs `SUPABASE_URL` and `SUPABASE_SECRET_KEY` (the project's secret key,
    `sb_secret_...`, or the legacy `service_role` key) in the API's env. The key bypasses
    RLS: Render and the local `.env` only, never Vercel or a `NEXT_PUBLIC_` name.
  - At startup the API looks up a user id that never exists; a missing or refused key,
    or a `SUPABASE_URL` that is not a URL, stops the start (`check SUPABASE_URL and
    SUPABASE_SECRET_KEY: …` or `… must be set …` in the log), and Render keeps the
    previous instance serving. Set the key on Render before
    deploying a version that needs it. A Supabase outage at startup only logs a warning.
  - The API tries the Auth delete three times. When it still fails after the rows are
    gone, the API answers 502, logs `sign-in user not deleted` with the `auth_user` id,
    and the dashboard says to try again; a retry finishes the job (a user already gone
    counts as deleted). Without a retry, delete that id under Authentication → Users.
- API keys are stored hashed and survive a dump/restore, so installed CLI hooks keep
  working after a cutover as long as the API URL stays the same.
