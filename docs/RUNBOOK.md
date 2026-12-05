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
  `SUPABASE_URL`, `SUPABASE_JWT_SECRET`, `TOKENMOTH_ADMIN_TOKEN`,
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
the CLI output.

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
- API keys are stored hashed and survive a dump/restore, so installed CLI hooks keep
  working after a cutover as long as the API URL stays the same.
