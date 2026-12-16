-- #352: the API reduces every path to its last segment before it stores a row (#351).
-- This applies the same reduction to the rows stored before that.
--
-- The functions below are the SQL form of clean_repo, clean_name, is_absolute_path and their
-- helpers in crates/api/src/main.rs, as of #351. They live in pg_temp and are dropped at the
-- end. One difference: a name is trimmed again after the reduction, and before the check for a
-- username, so that a second run of this file finds nothing left to change.
--
-- usage_buckets (0019) is not here: only an API that already reduces names writes it.
-- A raw path cannot be restored afterwards. No row is logged or copied.

-- Every row is computed, which can take longer than a role's default limit.
set local statement_timeout = 0;

-- The update below writes values it computed from a snapshot. Without the lock, a report that
-- arrives meanwhile would get its names and counts overwritten with the older ones. Reports wait
-- for the lock and time out if it lasts over 5 seconds (about 1 ms per row).
-- The lock needs a transaction. sqlx opens one; by hand, run the file with
-- `psql -1 -v ON_ERROR_STOP=1 -f`, else the lock fails and the rest runs without it.
lock table token_logs, repo_aliases, api_keys in share row exclusive mode;

-- Rust's str::trim(): all Unicode white space.
create or replace function pg_temp.tm_trim(s text) returns text language sql immutable as $$
  select btrim(s, U&' \0009\000A\000B\000C\000D\0085\00A0\1680\2000\2001\2002\2003\2004\2005\2006\2007\2008\2009\200A\2028\2029\202F\205F\3000')
$$;

create or replace function pg_temp.tm_has_separator(s text) returns boolean language sql immutable as $$
  select position('/' in s) > 0 or position('\' in s) > 0
$$;

-- `~name`, or a whole path folded into one name (`-Users-name-repo`, `C--Users-name-repo`).
create or replace function pg_temp.tm_hides_username(s text) returns boolean language sql immutable as $$
  select n like '~%'
      or ((n like '-%' or (substr(n, 2, 2) = '--' and octet_length(left(n, 1)) = 1))
          and (position('-users-' in n) > 0 or position('-home-' in n) > 0))
  from (select lower(pg_temp.tm_trim(s) collate "C") as n) x
$$;

-- `Users/<name>` or `home/<name>` at a filesystem root.
create or replace function pg_temp.tm_is_home(s text) returns boolean language sql immutable as $$
  select coalesce(
    n >= 2
    and lower(seg[n - 1]) in ('users', 'home')
    and (left(s, 1) in ('/', '\') or right(seg[1], 1) = ':')
    and ((n = 4 and (lower(seg[1]) like 'wsl%' or seg[1] = 'Volumes'))
         or not exists (
           select 1 from unnest(seg[1:n - 2]) r
           where not (right(r, 1) = ':' or octet_length(r) = 1
                      or r in ('mnt', 'cygdrive', 'var', 'usr', 'export', 'System', 'Volumes', 'Data')))),
    false)
  from (select seg, cardinality(seg) as n
        from (select array_remove(string_to_array(translate(s, '\', '/'), '/'), '') as seg) a) b
$$;

create or replace function pg_temp.tm_clean_repo(raw text) returns text language sql immutable as $$
  select case
    when pg_temp.tm_is_home(p) or name in ('', '.', '..', '~') or name ~ '^[A-Za-z]:$'
      or pg_temp.tm_hides_username(name) then 'unknown'
    else name
  end
  from (select p, pg_temp.tm_trim(substring(rtrim(p, '/\') from '[^/\\]*$')) as name
        from (select pg_temp.tm_trim(raw) as p) a) b
$$;

create or replace function pg_temp.tm_clean_name(raw text) returns text language sql immutable as $$
  select case when pg_temp.tm_has_separator(raw) or pg_temp.tm_hides_username(raw)
              then pg_temp.tm_clean_repo(raw) else raw end
$$;

-- For text a person typed ("work / laptop" stays).
create or replace function pg_temp.tm_clean_typed(raw text) returns text language sql immutable as $$
  select case when s ~ '^[/\\~]' or s ~* '^file:' or s ~ '^[A-Za-z]:[/\\]' or pg_temp.tm_hides_username(s)
              then pg_temp.tm_clean_repo(raw) else raw end
  from (select pg_temp.tm_trim(raw) as s) a
$$;

-- A whole number the API can hold (bigint), else null.
create or replace function pg_temp.tm_count(v jsonb) returns numeric language sql immutable as $$
  select case when jsonb_typeof(v) = 'number' and v #>> '{}' ~ '^-?[0-9]+$'
               and (v #>> '{}')::numeric between -9223372036854775808 and 9223372036854775807
              then (v #>> '{}')::numeric end
$$;

-- A merged count stops at the limit of bigint.
create or replace function pg_temp.tm_bigint(n numeric) returns bigint language sql immutable as $$
  select case when n is not null
              then greatest(least(n, 9223372036854775807), -9223372036854775808)::bigint end
$$;

-- `{name: count}`: counts under names that become equal are added up. Anything that is not a
-- whole number is dropped, as on ingest; a value that is no object becomes `{}`.
create or replace function pg_temp.tm_clean_counts(j jsonb) returns jsonb language sql immutable as $$
  select coalesce(jsonb_object_agg(name, total), '{}'::jsonb)
  from (
    select pg_temp.tm_clean_name(e.key) as name, pg_temp.tm_bigint(sum(pg_temp.tm_count(e.value))) as total
    from jsonb_each(case when jsonb_typeof(j) = 'object' then j else '{}'::jsonb end) e
    where pg_temp.tm_count(e.value) is not null
    group by 1
  ) m
$$;

-- `{model: [input, cache_read, cache_creation, output]}`: added up per position.
create or replace function pg_temp.tm_clean_usage(j jsonb) returns jsonb language sql immutable as $$
  select coalesce(jsonb_object_agg(name, counts), '{}'::jsonb)
  from (
    select name, jsonb_agg(total order by pos) as counts
    from (
      select pg_temp.tm_clean_name(e.key) as name, v.pos, pg_temp.tm_bigint(sum(coalesce(pg_temp.tm_count(v.n), 0))) as total
      from jsonb_each(case when jsonb_typeof(j) = 'object' then j else '{}'::jsonb end) e,
           jsonb_array_elements(case when jsonb_typeof(e.value) = 'array' then e.value
                                     else '[]'::jsonb end) with ordinality v(n, pos)
      group by 1, 2
    ) p
    group by name
  ) m
$$;

create or replace function pg_temp.tm_clean_list(j jsonb) returns jsonb language sql immutable as $$
  select coalesce(jsonb_agg(pg_temp.tm_clean_name(v.name) order by v.pos), '[]'::jsonb)
  from jsonb_array_elements_text(case when jsonb_typeof(j) = 'array' then j else '[]'::jsonb end)
       with ordinality v(name, pos)
  where v.name is not null
$$;

-- The last segment of a home directory: the username, if a session ran there.
create or replace function pg_temp.tm_home_name(path text) returns text language sql immutable as $$
  select case when pg_temp.tm_is_home(p) then pg_temp.tm_trim(substring(rtrim(p, '/\') from '[^/\\]*$')) end
  from (select pg_temp.tm_trim(path) as p) a
$$;

-- A group member that is a username goes, if no other session has a repo of that name. This runs
-- before the update, which removes the paths that show it. (Where only the username was stored
-- and no path, nothing tells it from a repo name, so it stays.)
delete from repo_aliases a
 where exists (select 1 from token_logs t
                where t.user_id = a.user_id and t.repo = a.repo
                  and pg_temp.tm_home_name(t.project_path) = t.repo)
   and not exists (select 1 from token_logs t
                where t.user_id = a.user_id and t.repo = a.repo
                  and pg_temp.tm_home_name(t.project_path) is distinct from t.repo);

-- session_id is unique in the whole table and the API refuses a path there, so no later report
-- can match such a row. A random id stays unique and, unlike a hash, cannot be checked against
-- a guessed path.
update token_logs t
   set session_id              = c.session_id,
       repo                    = c.repo,
       project_path            = c.project_path,
       model                   = c.model,
       source                  = c.source,
       mcp_servers             = c.mcp_servers,
       mcp_calls               = c.mcp_calls,
       model_usage             = c.model_usage,
       hook_overhead_breakdown = c.hook_overhead_breakdown
  from (
    select id,
           case when pg_temp.tm_has_separator(session_id) or pg_temp.tm_hides_username(session_id)
                then gen_random_uuid()::text else session_id end as session_id,
           -- Run from a home directory, the repo name was the username.
           case when pg_temp.tm_home_name(project_path) = repo
                then 'unknown' else pg_temp.tm_clean_repo(repo) end as repo,
           pg_temp.tm_clean_repo(project_path) as project_path,
           pg_temp.tm_clean_name(model) as model,
           pg_temp.tm_clean_name(source) as source,
           pg_temp.tm_clean_list(mcp_servers) as mcp_servers,
           pg_temp.tm_clean_counts(mcp_calls) as mcp_calls,
           pg_temp.tm_clean_usage(model_usage) as model_usage,
           pg_temp.tm_clean_counts(hook_overhead_breakdown) as hook_overhead_breakdown
      from token_logs
  ) c
 where c.id = t.id
   and (t.session_id, t.repo, t.project_path, t.model, t.source, t.mcp_servers, t.mcp_calls,
        t.model_usage, t.hook_overhead_breakdown)
       is distinct from
       (c.session_id, c.repo, c.project_path, c.model, c.source, c.mcp_servers, c.mcp_calls,
        c.model_usage, c.hook_overhead_breakdown);

-- A member name that is a path matches no session (token_logs.repo has been a plain name since
-- 0014), and one that hides a username now belongs to 'unknown'. Renaming either could pull
-- other sessions into the group, so the entry goes. The sessions stay.
delete from repo_aliases where repo is distinct from pg_temp.tm_clean_repo(repo);

-- A group named with a path gets the reduced name if the user has no other group, member or
-- repo of that name. Otherwise it is dissolved: renaming would merge unrelated sessions.
delete from repo_aliases a
 using (select distinct user_id, group_name, pg_temp.tm_clean_typed(group_name) as name
          from repo_aliases) g
 where g.user_id = a.user_id and g.group_name = a.group_name and g.name <> g.group_name
   and (g.name = 'unknown'
        or exists (select 1 from token_logs t where t.user_id = g.user_id and t.repo = g.name)
        or exists (select 1 from repo_aliases m
                    where m.user_id = g.user_id
                      and (m.repo = g.name
                           or (m.group_name <> g.group_name
                               and pg_temp.tm_clean_typed(m.group_name) = g.name))));

update repo_aliases
   set group_name = pg_temp.tm_clean_typed(group_name)
 where group_name is distinct from pg_temp.tm_clean_typed(group_name);

update api_keys
   set label = pg_temp.tm_clean_typed(label)
 where label is distinct from pg_temp.tm_clean_typed(label);

drop function pg_temp.tm_clean_list(jsonb);
drop function pg_temp.tm_clean_usage(jsonb);
drop function pg_temp.tm_clean_counts(jsonb);
drop function pg_temp.tm_bigint(numeric);
drop function pg_temp.tm_count(jsonb);
drop function pg_temp.tm_home_name(text);
drop function pg_temp.tm_clean_typed(text);
drop function pg_temp.tm_clean_name(text);
drop function pg_temp.tm_clean_repo(text);
drop function pg_temp.tm_is_home(text);
drop function pg_temp.tm_hides_username(text);
drop function pg_temp.tm_has_separator(text);
drop function pg_temp.tm_trim(text);
