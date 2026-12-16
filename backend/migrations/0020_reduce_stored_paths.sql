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
  from (select lower(pg_temp.tm_trim(s)) as n) x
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

-- A bigint column of the API cannot hold more, so a merged count stops there.
create or replace function pg_temp.tm_bigint(n numeric) returns bigint language sql immutable as $$
  select greatest(least(n, 9223372036854775807), -9223372036854775808)::bigint
$$;

-- `{name: count}`: counts under names that become equal are added up. Anything that is not a
-- whole number is dropped, as on ingest; a value that is no object becomes `{}`.
create or replace function pg_temp.tm_clean_counts(j jsonb) returns jsonb language sql immutable as $$
  select coalesce(jsonb_object_agg(name, total), '{}'::jsonb)
  from (
    select pg_temp.tm_clean_name(e.key) as name, pg_temp.tm_bigint(sum((e.value #>> '{}')::numeric)) as total
    from jsonb_each(case when jsonb_typeof(j) = 'object' then j else '{}'::jsonb end) e
    where case when jsonb_typeof(e.value) = 'number' and e.value #>> '{}' ~ '^-?[0-9]+$'
               then (e.value #>> '{}')::numeric between -9223372036854775808 and 9223372036854775807
               else false end
    group by 1
  ) m
$$;

-- `{model: [input, cache_read, cache_creation, output]}`: added up per position.
create or replace function pg_temp.tm_clean_usage(j jsonb) returns jsonb language sql immutable as $$
  select coalesce(jsonb_object_agg(name, counts), '{}'::jsonb)
  from (
    select name, jsonb_agg(total order by pos) as counts
    from (
      select pg_temp.tm_clean_name(e.key) as name, v.pos, pg_temp.tm_bigint(sum((v.n)::numeric)) as total
      from jsonb_each(j) e, jsonb_array_elements_text(e.value) with ordinality v(n, pos)
      group by 1, 2
    ) p
    group by name
  ) m
$$;

create or replace function pg_temp.tm_clean_list(j jsonb) returns jsonb language sql immutable as $$
  select coalesce(jsonb_agg(pg_temp.tm_clean_name(v.name) order by v.pos), '[]'::jsonb)
  from jsonb_array_elements_text(j) with ordinality v(name, pos)
$$;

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
           case when pg_temp.tm_is_home(pg_temp.tm_trim(project_path))
                 and repo = pg_temp.tm_trim(substring(rtrim(pg_temp.tm_trim(project_path), '/\') from '[^/\\]*$'))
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
-- other sessions into the group, so the entry goes. The sessions stay. A group whose own name
-- comes down to 'unknown' is dissolved for the same reason.
delete from repo_aliases
 where repo is distinct from pg_temp.tm_clean_repo(repo)
    or (group_name is distinct from pg_temp.tm_clean_typed(group_name)
        and pg_temp.tm_clean_typed(group_name) = 'unknown');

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
drop function pg_temp.tm_clean_typed(text);
drop function pg_temp.tm_clean_name(text);
drop function pg_temp.tm_clean_repo(text);
drop function pg_temp.tm_is_home(text);
drop function pg_temp.tm_hides_username(text);
drop function pg_temp.tm_has_separator(text);
drop function pg_temp.tm_trim(text);
