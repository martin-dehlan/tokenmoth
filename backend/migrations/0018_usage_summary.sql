-- Usage summary for the operator (#345): one row of totals, read through the ops-read edge
-- function as `bash scripts/ops_read.sh usage_summary`. No ids, e-mails, repo names or
-- per-account rows.

-- The CLI version that sent the session. Null for every row until a CLI sends it. The check
-- keeps free text out of the summary; the API stores null for any other shape.
alter table token_logs add column if not exists cli_version text
  constraint token_logs_cli_version_shape
  check (cli_version ~ '^[0-9]{1,4}\.[0-9]{1,4}\.[0-9]{1,4}$');

-- Accounts count by when they sent data: the later of created_at (first received, so a backfill
-- of old sessions counts when it arrives) and ended_at (a live report that fires again moves it
-- to now). Sessions count by ended_at, so a backfill does not look like new use. ended_at comes
-- from the client on a backfill: one in the future (a wrong clock) counts in neither window.
-- The counts are integers because the edge function returns a bigint as a JSON string.
create or replace view ops.usage_summary as
with logs as (
  select user_id, cli_version, past_end as ended_at, greatest(created_at, past_end) as sent_at
  from public.token_logs,
       lateral (select case when ended_at <= now() then ended_at end as past_end) e
),
versions as (
  select coalesce(cli_version, 'unknown') as version,
         count(distinct user_id) as accounts, -- an account that updated counts once per version
         count(*) filter (where ended_at >= now() - interval '30 days') as sessions
  from logs
  where sent_at >= now() - interval '30 days'
  group by 1
)
select
  (select count(distinct user_id)::integer from logs where sent_at >= now() - interval '7 days')
    as active_accounts_7d,
  (select count(distinct user_id)::integer from logs where sent_at >= now() - interval '30 days')
    as active_accounts_30d,
  (select count(*)::integer from logs where ended_at >= now() - interval '7 days') as sessions_7d,
  (select count(*)::integer from logs where ended_at >= now() - interval '30 days') as sessions_30d,
  (select count(*)::integer from logs) as sessions_total,
  (select coalesce(jsonb_agg(jsonb_build_object(
            'version', version, 'accounts', accounts, 'sessions', sessions)
            order by accounts desc, sessions desc, version), '[]'::jsonb)
   from versions) as cli_versions_30d,
  -- 0 = budget off, 50 = the column default (0010), which nobody chose. An account that picked
  -- exactly 50 cannot be told apart and is not counted.
  (select count(*)::integer from public.users where budget_usd not in (0, 50)) as accounts_with_budget,
  (select count(distinct user_id)::integer from public.repo_aliases) as accounts_with_repo_groups;

comment on view ops.usage_summary is
  'Operator totals only (#345). Read by the ops-read edge function; no grants to any role.';

-- The view runs with its owner's rights, so a grant on it would bypass RLS: take back whatever
-- default privileges gave. The Supabase roles do not exist on plain Postgres (see 0017).
revoke all on ops.usage_summary from public;
do $$
declare
  r text;
begin
  foreach r in array array['anon', 'authenticated', 'service_role'] loop
    if exists (select 1 from pg_catalog.pg_roles where rolname = r) then
      execute format('revoke all on ops.usage_summary from %I', r);
    end if;
  end loop;
end
$$;
