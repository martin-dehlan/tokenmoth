-- #344: correct totals.
--
-- counting_version: how the CLI counted this row. 1 = every transcript line, no
--   subagents (all CLI versions up to 0.1.9, which do not send the field): an old
--   estimate. 2 = each response once, subagents included. A row is never replaced
--   by one with a lower version.
-- usage_buckets: the row's tokens split by everything a price depends on:
--   [{ model, subagent, fast, over_100k,
--      input, cache_read, cache_write_5m, cache_write_1h, output }]
--   Sums to the row's token columns. Model names, flags and counts only, never
--   content. '[]' for version 1 rows: cost then falls back to model_usage.
--
-- Expand-only: the API before this change ignores both columns. It would also update a
-- version 2 row without them, so the API goes out before the first CLI that sends version 2.
alter table token_logs
    add column if not exists counting_version smallint not null default 1,
    add column if not exists usage_buckets jsonb not null default '[]'::jsonb;
