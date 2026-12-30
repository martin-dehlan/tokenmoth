# 🦋 TokenMoth

**See where your Claude Code tokens actually go** — per Git repo, down to the single
session. A tiny Rust ingestion API, a zero-setup CLI that installs a Claude Code hook,
and a clean light/dark Next.js dashboard.

<p align="center">
  <a href="https://tokenmoth.com"><img src="https://img.shields.io/badge/live-tokenmoth.com-1a7f64" alt="Live"></a>
  <img src="https://img.shields.io/badge/license-Apache--2.0-1a7f64.svg" alt="License: Apache 2.0">
  <img src="https://img.shields.io/npm/v/tokenmoth?color=cf6a1f&label=npm" alt="npm version">
  <img src="https://img.shields.io/badge/Claude%20Code-SessionEnd%20hook-cf6a1f" alt="Claude Code hook">
</p>

<p align="center">
  <a href="./docs/demo/tokenmoth-demo.mp4">
    <img src="./docs/demo/tokenmoth-demo.gif" alt="TokenMoth product tour: the dashboard, one repo in detail and the cost anatomy of a session" width="760">
  </a>
  <br>
  <em>The dashboard on demo data. <a href="./docs/demo/tokenmoth-demo.mp4">Watch the MP4</a>. Built with <a href="./scripts/README.md"><code>scripts/record-demo.mjs</code></a>.</em>
</p>

> ⚠️ Read [`AUDIT.md`](./AUDIT.md) first. Claude Code hook payloads do **not** carry
> token counts — usage is parsed from the session transcript. The architecture here is
> the corrected design, not the naive "forward the hook payload" one.

## Why

- **Per-repo attribution** — usage and cost split by Git project, not one global number.
- **Optimizer** — which MCP servers are set up vs actually get *called*, and what hooks and plugins inject.
- **Per-session anatomy** — input / output / cache, per model, per plugin, per run.
- **Hook & plugin cost** — what each injection quietly costs you per month.
- **Privacy-first** — transcripts parsed locally; only an aggregated, whitelisted summary leaves your machine.
- **Self-hostable** — point the CLI at your own API; your data never leaves your stack.

## How it works

```
Claude Code session ends
        │  SessionEnd hook  (settings.json)
        ▼
tokenmoth report  ──reads──► transcript JSONL  (each response once, plus subagents)
        │                   derives repo via git
        │  POST /v1/telemetry   Authorization: Bearer tf_...
        ▼
tokenmoth-api (Axum)  ──upsert (UNIQUE session_id)──►  Postgres
        ▲
        │  GET (dashboard)
Next.js dashboard
```

## Privacy — what leaves your machine

Transcripts are parsed **locally**; one aggregated summary per session is sent:
session id, repo **basename** (never the absolute path), model names, token counts,
hook/MCP names with overhead counts, a downsampled per-turn token series, and the
version of the TokenMoth CLI (e.g. `0.1.9`). Token counts are split by model, main thread
or subagent, fast mode, prompts over 100k tokens and cache lifetime, with a number for the
counting version. Outside a git repo, the folder's name stands in for the repo. Claude
Desktop sessions also carry the fixed `source` value `desktop_mcp`.
Never sent: transcript content, prompts, code, file paths, usernames, env vars.
Each payload is a whitelist enforced by a unit test
(`telemetry_body_only_whitelisted_fields_no_absolute_path`,
`desktop_body_only_whitelisted_fields_no_absolute_path`), and the API reduces a path
from an older CLI to its last folder name before storing it. Full dev-readable
breakdown: [tokenmoth.com/data](https://tokenmoth.com/data). Zero-trust option:
self-host (below) and point the CLI at your own API.

Verify it yourself — prints the exact payload for your most recent session,
needs no key, sends nothing:

```bash
npx tokenmoth report --dry-run
```

## Repo layout

```
backend/
  crates/api/      Axum + SQLx ingestion API   (POST /v1/telemetry, /health)
  crates/cli/      tokenmoth CLI                 (setup + report subcommands)
  migrations/      Postgres schema (sqlx migrate)
  seed.sql         dev user + API key
frontend/          Next.js + Tailwind neo-brutalist dashboard
AUDIT.md           architecture audit & corrections
```

## Use it yourself (durable local stack)

The fastest way to actually track your own Claude Code usage. Requires Docker
(OrbStack/Docker Desktop) and Rust (`rustup`).

```bash
# 1. bring up an always-on Postgres + API (restart: unless-stopped).
#    The API self-runs migrations and bootstraps the key in docker-compose.yml.
docker compose up -d --build          # API on http://localhost:8080

# 2. install the CLI and register the Claude Code hook.
./scripts/install.sh tm_user_123 http://localhost:8080

# 3. finish a Claude Code session in any git repo — it logs on SessionEnd.
#    remove anytime:  tokenmoth uninstall
```

Open the dashboard (`frontend`, below) and your repos appear as you work. Change
`TOKENMOTH_BOOTSTRAP_KEY` in `docker-compose.yml` to your own secret. Data persists in
the `tokenmoth_pg` volume across restarts. For a cloud deploy instead, see **Hosting**.

## Backend — run locally (without Docker)

Requires Rust (`rustup`) and Postgres.

```bash
cd backend
cp .env.example .env            # set DATABASE_URL
createdb tokenmoth               # or point DATABASE_URL at any Postgres
cargo run -p tokenmoth-api       # runs migrations, listens on :8080
psql "$DATABASE_URL" -f seed.sql   # creates dev key tm_user_123
```

### Endpoints

| Method | Path             | Auth            | Body                         |
|--------|------------------|-----------------|------------------------------|
| GET    | `/health`        | none            | —                            |
| POST   | `/v1/telemetry`  | `Bearer <key>`  | aggregated session usage JSON |
| POST   | `/v1/limits`     | `Bearer <key>`  | limit percentages of a session (opt-in) |
| DELETE | `/v1/limits`     | `Bearer <key>`  | — (turns it off, deletes the readings) |

## CLI — install the hook

All paths ship the same prebuilt `tokenmoth` binary — **no Rust toolchain, no
compile** needed to use it. Pick one:

**npm** (every Claude Code user already has Node — lowest friction):

```bash
npx -y tokenmoth@latest setup --api-url https://api.tokenmoth.com   # one-off, no install; asks for your key
npm install -g tokenmoth                  # or install globally
```

**curl / PowerShell** (no Node):

```bash
curl -fsSL https://get.tokenmoth.com/install.sh | sh          # macOS / Linux
irm  https://get.tokenmoth.com/install.ps1 | iex              # Windows (PowerShell)
```

Then register the hook:

```bash
tokenmoth setup --api-url https://api.tokenmoth.com   # paste your key when asked
```

Installers download the right binary for your OS/arch (macOS + Linux arm64/x64,
Windows x64) from [GitHub Releases](https://github.com/martin-dehlan/tokenmoth/releases)
and verify its SHA-256 before installing. `get.tokenmoth.com` only redirects there.
Build + publish: `.github/workflows/release.yml`.
npm wrapper lives in [`npm/`](./npm).

**From source:**

```bash
cd backend
cargo install --path crates/cli      # installs `tokenmoth`
tokenmoth setup --key tm_user_123 --api-url http://localhost:8080
```

This deep-merges a `SessionEnd` hook into `~/.claude/settings.json`
(use `--local` for the project's `.claude/settings.json`), **preserving all existing
settings**. The installed hook runs `tokenmoth report --detach`, which re-spawns in the
background and returns instantly so SessionEnd never blocks — the orphaned child parses
the transcript and POSTs usage. Repo name is auto-detected per project.

Nothing in the dashboard? `tokenmoth status` checks the hooks, the key and the server, shows
the last report, and names the fix for each problem.

Remove the hook cleanly with `tokenmoth uninstall` (touches only tokenmoth's entry).

### Limits per repo (opt-in)

`tokenmoth limits on` shows in the dashboard which repo used up your weekly and 5-hour
limit. Claude Code passes the limit percentages only to its
[status line](https://code.claude.com/docs/en/statusline), so this wraps the status line
command in `~/.claude/settings.json`: yours keeps running with the same input and output.
`tokenmoth limits off` (or `uninstall`) puts it back; `off` also deletes the readings on the
server. A `statusLine` in a project's own settings overrides the one in your user settings,
so nothing is recorded in that project. On Windows, turn it off before you remove the binary or
clear the npx cache, else the status line stays empty. The split is an estimate, because the limits also
include use outside Claude Code. Every sent field: [tokenmoth.com/data](https://tokenmoth.com/data#limits).

## Frontend — run the dashboard

```bash
cd frontend
npm install
cp .env.example .env.local     # set NEXT_PUBLIC_SUPABASE_URL, NEXT_PUBLIC_SUPABASE_ANON_KEY, NEXT_PUBLIC_TOKENMOTH_API_URL
npm run dev                    # http://localhost:3000
```

The dashboard reads per-repo rollups from the API with the signed-in user's
Supabase token. The three values above are required: a missing or malformed one
fails `npm run dev` and `next build` with the variable's name (`lib/envSchema.ts`).
`TOKENMOTH_API_URL` is optional and overrides the API URL the server uses.

### Style

Light, editorial "notebook" surface (`--canvas #fbfbfa`) with near-black ink
(`#1f2328`), a teal accent used sparingly (`#1a7f64`) and a copper moth-body highlight
(`#cf6a1f`). JetBrains Mono for figures. Full light **and** dark theme.

## Hosting

Self-host anywhere — nothing here is platform-specific:

- **API** — a single static Rust binary + Postgres, so any container or VM host works
  (Render as shown below, Fly.io, Railway, a VPS, …).
- **Frontend** — a standard Next.js app: any Node host, or a static export behind your CDN.

## Status

Live at [tokenmoth.com](https://tokenmoth.com). Open source under Apache-2.0.
See the GitHub issues & milestones for the roadmap — contributions welcome.

## Security — secret scanning

[gitleaks](https://github.com/gitleaks/gitleaks) guards against committing secrets:

```bash
brew install gitleaks            # one-time
git config --unset core.hooksPath     # only if you set it for the old .githooks/ folder
bash scripts/install-git-hooks.sh     # once per clone: install the pre-commit hook
```

- **Pre-commit hook** (`scripts/git-hooks/pre-commit`) blocks any commit containing a secret.
- **CI** (`.github/workflows/secret-scan.yml`) runs `scripts/check_secrets.sh` on every PR as a backstop.
- All `.env` / `.env.local` files are gitignored — keep real keys there, never in tracked files.

## Deploy (hosted tokenmoth.com)

The hosted instance runs the API as a Docker image on **Render** (Frankfurt), the
dashboard on **Vercel**, Postgres + Auth on **Supabase** (eu-west-1), and CLI binaries
on **GitHub Releases**. Every deploy goes through the CLI or API:

```bash
scripts/deploy-api.sh   # build amd64 image → GHCR → trigger Render deploy (runs migrations)
scripts/deploy-web.sh   # vercel deploy --prod of frontend/
```

Use the Supabase **session pooler (:5432)** for `DATABASE_URL`. Secrets live only in
gitignored `.env` / `.env.tools` and in each platform's env settings, never in the
repo. [`docs/RUNBOOK.md`](docs/RUNBOOK.md) covers the CLI release, DNS and moving to
new accounts.
