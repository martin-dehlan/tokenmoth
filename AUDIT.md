# tokenmoth — Architecture Audit

This document records the technical audit performed before implementation, and the
design corrections that followed. Read it before changing the hook/CLI/ingestion path.

## Finding 1 — Claude Code hooks do NOT carry token counts 🔴

The original plan assumed the `SessionEnd`/`Stop` hook JSON payload contains
`input_tokens`, `output_tokens`, `cache_read_input_tokens`,
`cache_creation_input_tokens`. **It does not.**

Real payloads:

```jsonc
// Stop
{ "session_id": "...", "transcript_path": "...", "cwd": "...",
  "hook_event_name": "Stop", "stop_hook_active": false }

// SessionEnd
{ "session_id": "...", "transcript_path": "...", "cwd": "...",
  "hook_event_name": "SessionEnd", "reason": "exit" }
```

Token usage lives in the **transcript JSONL** at `transcript_path`. Each assistant
message has a `message.usage` object with the four counts.

**Correction:** `tokenmoth report` reads `transcript_path`, sums `usage` across
messages, then POSTs the aggregate. The hook payload is *not* forwarded verbatim.

**Correction 2 (#344):** summing every line is wrong in four ways, all fixed since
counting version 2:

- One response spans several transcript lines (one per content block), each with the
  same `usage`. `usage` is kept once per `message.id`, across all files of the session.
- Subagents write their own files, `<session id>/subagents/agent-*.jsonl` beside the
  main transcript (older versions: `agent-*.jsonl` in the project folder, or
  `isSidechain` lines in the main file). They are read with their session and stay
  separable (`usage_buckets[].subagent`). Per-turn data covers the main thread only.
- One session can span several main files (a continuation names the session in its lines,
  not in its file name). `backfill` counts them together. The live
  report reads only the hook's transcript and the file named after the session, not every
  project folder on each turn, so it can miss a continuation. A report that finds no line of its
  session sends nothing: zeros would replace a good row.
- Prices depend on the model **version**, cache lifetime, fast mode and, for some
  models, prompt size. The table with its source and date is
  `backend/crates/api/src/pricing.rs`; an unlisted version uses the newest listed one
  of its family (`claude-3-…` ids the oldest), an unknown family the newest Opus, and the
  dashboard says so. Batch
  and US-only inference prices are not applied.

Summaries without `counting_version` (CLI up to 0.1.9) are stored as version 1 and shown
as old estimates. `tokenmoth backfill` replaces them while the transcript still exists; a
row never goes back to a lower version. The API names the version it stores in
`x-tokenmoth-counting-version`; without it `backfill` does not save its cutoff.

## Finding 2 — "Zero latency guaranteed" is false 🔴

- `SessionEnd` fires at shutdown — it is **not** in the interactive typing loop, so
  "latency during active typing" is a category error there.
- `Stop` fires after **every** assistant turn. Claude Code **waits** for hooks
  (default 60s timeout), so a synchronous `Stop` hook *can* add per-turn latency.
- Nothing "guarantees absolutely zero."

**Correction:** track on `SessionEnd` (once per session). `report` uses a short (5s)
HTTP timeout and swallows all errors so a slow/failed network call never surfaces to
the user. For a stricter no-block guarantee, wire it detached.

## Finding 3 — API key in query string leaks 🟠

Keys in `?key=` land in access logs, proxies and `ps` output.
**Correction:** auth via `Authorization: Bearer <key>`. Repo name travels in the body.

## Finding 4 — One global hook can't hardcode one repo 🟠

A hook installed once in `~/.claude/settings.json` runs across all projects, so it
cannot bake in a single repo name. **Correction:** `report` derives the repo at
runtime from `cwd` (`git -C <cwd> rev-parse --show-toplevel` → basename).

## Finding 5 — Idempotency 🟠

`SessionEnd` can fire on `clear`/`logout`/`exit`. **Correction:** `token_logs` has
`UNIQUE(session_id)` and the API upserts, so re-fires update instead of double-billing.

**Correction 2 (#396):** the transcript is written asynchronously, so a hook can run before
the last response of its turn is in the file. Each report notes the transcript's size in
`~/.tokenmoth/sessions/<session id>.json` (local only: it holds paths and a fingerprint of
the key, never the key). The background report looks once more after two seconds. It then
sends sessions of the same server and account again whose transcript has grown since and is
no longer being written to. The upsert keeps this from counting twice. A session
whose hooks never ran has no note; only `backfill` finds it.

**Correction 3 (#397):** a report that failed to send was dropped. The note is now written
before the request, with size 0 until the API has stored a report, so the same background step
sends the session once the API answers. Only 400, 413, 415 and 422 judge the summary and drop
the note; any other failure keeps it and ends the run. A note waits for the key it was made
with, because another key can belong to another account: `setup` then names `backfill`, which
sends with the new key and includes waiting sessions older than its cutoff.

`~/.tokenmoth/last-report.json` holds the time of the last stored report for `tokenmoth status`
(#398). `status` runs the program and asks the server of the hook in the user's own settings.
A project's settings can come with a cloned repo, so they are used only with `--local`.

## Finding 6 — Stack verdict 🟢

- **Rust / Axum / Tokio / SQLx / Postgres** ingestion: approved (cheap, predictable
  high-throughput inserts).
- **Next.js + Tailwind** over **Leptos/WASM**: approved — mature neo-brutalist/chart
  component ecosystem, no WASM bundle weight, fast styling iteration. Leptos perf is
  fine but the dashboard tooling around it is thin.
- **Hosting:** not Vercel (project preference). Target Fly.io / Railway / self-host.
