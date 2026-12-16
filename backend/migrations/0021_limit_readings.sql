-- #346: the weekly and 5-hour limit per repo (opt-in).
--
-- users.limits_on: the account turned the option on (`tokenmoth limits on`). While it
--   is off, a reading that arrives is dropped. Off = the dashboard shows how to turn it on and nothing else.
-- limit_readings: the percentages Claude Code passes to its status line, one row per
--   session and changed value. Percentages count for the whole Claude account, so the share
--   of a repo is worked out when read (limits.rs): an increase goes to the repo of the
--   session that reported it. No path, no prompt, no token count.
--
-- Expand-only: an API without this change ignores both.
alter table users add column if not exists limits_on boolean not null default false;

create table if not exists limit_readings (
    id           bigint generated always as identity primary key,
    user_id      uuid not null references users(id) on delete cascade,
    limit_window text not null check (limit_window in ('five_hour', 'seven_day')),
    -- Rounded to the minute by the API: the key of one window.
    resets_at    timestamptz not null,
    session_id   text not null check (char_length(session_id) between 1 and 200),
    repo         text not null check (char_length(repo) between 1 and 255),
    used_pct     double precision not null check (used_pct between 0 and 100),
    created_at   timestamptz not null default now(),
    -- Also the index for every read: user and window first.
    unique (user_id, limit_window, resets_at, session_id, used_pct)
);

-- The API reads and writes as the table owner. No policies: the Supabase client roles get
-- nothing. Those roles do not exist on plain Postgres (see 0017).
alter table limit_readings enable row level security;
do $$
declare
  r text;
begin
  foreach r in array array['anon', 'authenticated', 'service_role'] loop
    if exists (select 1 from pg_catalog.pg_roles where rolname = r) then
      execute format('revoke all on public.limit_readings from %I', r);
      execute format('revoke all on sequence public.limit_readings_id_seq from %I', r);
    end if;
  end loop;
end
$$;
