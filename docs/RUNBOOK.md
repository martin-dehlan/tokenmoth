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

### Full release (API, function, dashboard, CLI)

When one release changes more than one piece, this is the order. Each step is safe with the
pieces before it already new and the ones after it still old. The numbers `ops_read.sh`
prints, and any row count, never go into an issue, PR or commit (public repo).

The order was rehearsed on a local stack with made-up data for the release after CLI 0.1.9
(migrations 0018 to 0021, #366). Render, Vercel, GHCR and npm were not part of that. What
applies to that release only is marked **0.1.9 →**.

Run everything in one shell at the root of the main checkout, with both env files loaded:

```sh
set -a; . ./.env; . ./.env.tools; set +a
printf '%s' "$GITHUB_TOKEN" | docker login ghcr.io -u martin-dehlan --password-stdin
unset GITHUB_TOKEN
export PATH="$(brew --prefix libpq)/bin:$PATH"
API_IMAGE=ghcr.io/martin-dehlan/tokenmoth-api
```

`GITHUB_TOKEN` is for GHCR only. While it is set, `gh` and `git push` use it instead of your own
login and may be refused; `scripts/deploy-api.sh` loads it again by itself.

**Before**

1. Merge what belongs to the release, and last the version bump (*CLI release*, step 1).
   **0.1.9 →** #367 is part of it. Then `git switch main && git pull --ff-only`: the deploy scripts
   build the checkout they live in. Check: `git status -sb` shows `main` level with
   `origin/main` and nothing modified.
2. Env on Render: `SUPABASE_URL` and `SUPABASE_SECRET_KEY` are set, or the new version does not
   start (*Notes*). **0.1.9 →** if `POSTHOG_KEY` is set, remove it: the running version sends an
   event per new session as long as it is there, whatever the visitor chose in the cookie banner.
3. Release workflow: `gh workflow list` shows `release` as active, `gh variable list` shows
   `PUBLISH_NPM` as `true`, and the npm token behind `NPM_TOKEN` has not expired (npmjs.com →
   Access Tokens).
4. Public copy that changed: in another shell (no secrets in a build), run
   `(set -a; . ./.env.ci.example; set +a; npm run build)` in `frontend/`, then `check_copy.py`
   (English) and `check_prices.py` on the built pages (CLAUDE.md, *Commands*). Expected: 5/5,
   and `ok` for the prices. **0.1.9 →** `data.html`, `en/datenschutz.html` and
   `de/datenschutz.html` in `frontend/.next/server/app/`.
5. Keep what is live now, for the way back. Do it once per release, before the first deploy: a
   second run would keep the new image. From the list, note the URL of the live deployment.
   ```sh
   docker buildx imagetools create -t "$API_IMAGE:previous" "$API_IMAGE:latest"
   vercel ls --environment production
   ```
6. Dump, into a folder outside the repo (`D=<folder>`):
   ```sh
   psql "$DATABASE_URL" -Atc 'show server_version'
   scripts/db-dump.sh "$D/full.sql"
   pg_dump "$DATABASE_URL" --data-only --no-owner --no-privileges \
     -t public.users -t public.api_keys -t public.token_logs -t public.repo_aliases -f "$D/rows.sql"
   grep -c '^COPY public' "$D/rows.sql"
   ```
   The last line prints 4. `rows.sql` is the way back for the data; `full.sql` only restores into a
   new project. On a server older than 17, delete the line `SET transaction_timeout = 0;` from
   `rows.sql`, or the restore stops there. Both files hold user data: delete them once the
   release is confirmed.
7. **0.1.9 →** Count the rows: `select count(*) from token_logs`. Migration 0020 locks the table
   for about 1 ms per row, and a report that waits over 5 seconds is lost until that session
   reports again or is backfilled. Above about 5,000 rows, pick a quiet time.

**Release**

1. **API:** `scripts/deploy-api.sh`. The migrations run on start.
   - Check: Render shows the deploy as **Live** and the old instance is gone, then
     `curl https://api.tokenmoth.com/health` answers `ok`. **0.1.9 →** `/v1/limits` answers 401, no
     longer 404.
   - Way back: *API* below.
2. **0.1.9 → Paths again:** while both instances ran, the old one could still store a full path. Once
   it is gone, run 0020 again. `-1` is required.
   ```sh
   psql "$DATABASE_URL" -1 -v ON_ERROR_STOP=1 -f backend/migrations/0020_reduce_stored_paths.sql
   ```
   - Check: run it once more; every `UPDATE` and `DELETE` line now says 0.
   - Way back: none. Only the dump has the old values.
3. **Function:** the `supabase functions deploy` line in *Ops read*, step 2.
   - Check: `bash scripts/ops_read.sh usage_summary` prints one row.
   - Way back: nothing depends on it but `ops_read.sh`; fix it and deploy again.
4. **Dashboard:** `scripts/deploy-web.sh`. It goes before the CLI, so `/data` and the privacy policy
   name each field before a CLI sends it.
   - Check: signed in, the home page shows data; `https://tokenmoth.com/data` lists the new fields.
   - Way back: `vercel rollback <the URL from Before, step 5>`. On the
     Hobby plan that works only for the deployment right before the live one. After it, the next deploy
     does not go live by itself: `vercel promote <its URL>`.
5. **CLI:** right after step 4, tag and run `release.yml` (*CLI release*, steps 2 to 5). Until it is out,
   `@latest` is the old version and commands the dashboard shows for the new one do nothing new.
   - Check: `npm view tokenmoth version` and `npx -y tokenmoth@latest --version` print the new
     version.
   - Way back: *CLI* below.
6. **Each machine, in a new shell:** `npx -y tokenmoth@latest setup`. **0.1.9 →** then
   `npx -y tokenmoth@latest backfill`, which replaces the old estimates.
   - Check: it ends with `failed 0` and prints no note about an older API version. The dashboard
     notice on old estimates then counts only sessions whose transcript is gone.
   - Way back: not needed. A machine still on the old CLI keeps working and can't overwrite
     corrected sessions.

**Way back**

- **API: fix forward if you can.** After the migrations ran, the previous image does not start
  (`migration 18 was previously applied but is missing in the resolved migrations`). That also
  hits the *old instance*: if the new one fails after migrating, the old one serves only until
  it restarts or Render puts it to sleep. To go back anyway, if the previous version works on the
  new schema (rehearsed for 0018 to 0021), take the new migrations off the list, then put the
  previous image back. 17 is the last migration the previous image knows:
  ```sh
  psql "$DATABASE_URL" -c 'delete from _sqlx_migrations where version > 17'
  docker buildx imagetools create -t "$API_IMAGE:latest" "$API_IMAGE:previous"
  ```
  Then in Render: the API service → **Manual Deploy** → **Deploy latest reference**. The next
  regular deploy applies the same migrations again. **0.1.9 →** while the old API runs, it stores
  full paths again and overwrites corrected sessions with whatever a CLI reports, and those stay
  marked as corrected. So after the next deploy, repeat step 2 and run `backfill --full` with the
  new CLI on each machine.
- **Data:** `scripts/db-restore.sh` can't restore a full dump over the live project (`must be
  owner of event trigger …`); it is for a new one. To put the rows back:
  ```sh
  psql "$DATABASE_URL" -1 -v ON_ERROR_STOP=1 \
    -c 'truncate public.users, public.api_keys, public.token_logs, public.repo_aliases cascade' \
    -f "$D/rows.sql"
  ```
  **This deletes everything that arrived since the dump**, and `cascade` empties
  `limit_readings`. Accounts deleted since the dump come back with their data, although these
  people asked for deletion. Delete them again; the other tables follow. Run it as
  `select count(*) from …` first:
  ```sql
  delete from public.users u where u.supabase_user_id is not null
    and not exists (select 1 from auth.users a where a.id = u.supabase_user_id);
  ```
  If step 6 already ran, its corrections are gone too: run `backfill --full` on each machine (a
  plain `backfill` skips what it sent before). **0.1.9 →** the dump has the full paths, so
  repeat step 2. It also predates `limits_on`, so limits are off for everyone until they run
  `tokenmoth limits on` again.
- **CLI:** `npm dist-tag add tokenmoth@<previous> latest` (needs an npm login with write access),
  and mark the previous GitHub Release as latest. The previous CLI works with the new API. Never
  unpublish. **0.1.9 →** it has no `limits` command: run `tokenmoth limits off` before going back.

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

1. Bump `backend/crates/cli/Cargo.toml` (and with it `backend/Cargo.lock`) and
   `npm/package.json` to the new version, add the version to `CHANGELOG.md`, then merge to
   `main`. Before that, check the build on Linux and on a Mac. It installs the packed npm
   files into a temporary home folder and talks only to a stand-in server on the same machine:
   ```sh
   (cd backend && cargo build --release --locked -p tokenmoth-cli)
   node scripts/check_cli_install.mjs backend/target/release/tokenmoth
   ```
2. Tag and dispatch. This also publishes npm (step 3):
   ```sh
   git tag cli-vX.Y.Z && git push origin cli-vX.Y.Z
   gh workflow run release.yml --ref main -f tag=cli-vX.Y.Z
   ```
3. The workflow builds 5 targets, attaches `tokenmoth-<target>.tar.gz` plus `.sha256` to
   the GitHub Release (marked latest), then publishes npm when the repo variable
   `PUBLISH_NPM=true`. That step needs the secret `NPM_TOKEN`, a granular token with
   write access to `tokenmoth`. An `E404` on `PUT registry.npmjs.org/tokenmoth`
   means the token has expired.
4. When the workflow has finished, replace the generated release notes with the version's part of
   the changelog:
   ```sh
   awk '/^## /{p=index($0,"[X.Y.Z]")>0; next} p' CHANGELOG.md > notes.md
   test -s notes.md && gh release edit cli-vX.Y.Z --notes-file notes.md && rm notes.md
   ```
5. Check: `npx -y tokenmoth@latest --version`, then `npx -y tokenmoth@latest status`.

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
