-- Deletion check: verify an account deletion on prod through the ops-read edge function
-- (supabase/functions/ops-read) without reading the auth schema. The ops schema, the ops_read
-- role, two check functions and their grants. Each function returns a boolean or a count, never
-- a row, and only ops_read may run it.
--
-- Differences from the shared template (skills: supabase-app-backend, deletion-check.sql):
-- - The API runs this file on plain Postgres too (docker compose, CI), where the Supabase roles
--   (anon, authenticated, service_role) and the auth schema do not exist: revokes from those
--   roles run only where the role exists, and auth.users is looked up at call time.
-- - TokenMoth's tables key on public.users.id, not on the auth user id: user_rows maps the auth
--   user id to users.supabase_user_id first, then counts the rows that hold that users.id.
-- - The role is optional. A self-hosted server may have no role named postgres, or run the
--   migrations as a role that cannot create roles: then ops_read is not created, the checks are
--   executable by their owner only, and the API starts as before. Role creation and the grant
--   also tolerate a parallel run (the test suite migrates many databases on one server, and
--   roles are per server).
-- Every statement can run again.

create schema if not exists ops;
revoke all on schema ops from public;

-- The role the ops-read function switches to (`set local role ops_read`) before a check. No
-- login, owns nothing, reads no table. Defence in depth only: the guard is the function's fixed
-- query and the execute grant below. Its one member is postgres: never grant it to another role.
do $$
begin
  if not exists (select 1 from pg_catalog.pg_roles where rolname = 'ops_read')
    and exists (select 1 from pg_catalog.pg_roles
                where rolname = current_user and (rolsuper or rolcreaterole)) then
    create role ops_read nologin;
  end if;
exception
  when duplicate_object or unique_violation then null; -- done by a parallel run
end
$$;
do $$
begin
  if exists (select 1 from pg_catalog.pg_roles where rolname = 'ops_read')
    and exists (select 1 from pg_catalog.pg_roles where rolname = 'postgres') then
    grant ops_read to postgres;
  end if;
exception
  when unique_violation then null;        -- done by a parallel run
  when insufficient_privilege then null;  -- ops_read made by another role: its admin grants it
end
$$;

-- Does an auth user with this e-mail still exist? The argument is the hex sha256 of the e-mail,
-- trimmed and in lower case, never the address. A boolean on a hash is an enumeration oracle:
-- whoever can call it can test any address they know. Acceptable only because ops_read, behind
-- the owner's OPS_READ_KEY, is its one caller.
create or replace function ops.account_exists(email_sha256 text)
returns boolean
language plpgsql
stable
security definer
set search_path = ''
as $$
begin
  if email_sha256 is null or email_sha256 !~ '^[0-9a-f]{64}$' then
    raise exception 'email_sha256: 64 lower-case hex characters' using errcode = '22023';
  end if;
  return exists (
    select 1 from auth.users u
    where encode(sha256(convert_to(lower(btrim(u.email)), 'UTF8')), 'hex') = email_sha256
  );
end
$$;

-- How many public rows still belong to this Supabase auth user id: the public.users rows linked
-- to it (supabase_user_id), plus every row whose uuid column user_id holds one of those users.id
-- values or the auth id itself, plus every column with a foreign key to auth.users. 0 after a
-- complete deletion. The users row is the link from the auth id to the rest: once it is gone,
-- the foreign keys (on delete cascade) have removed the rows that pointed to it.
create or replace function ops.user_rows(user_uuid text)
returns integer
language plpgsql
stable
security definer
set search_path = ''
as $$
declare
  auth_users regclass := pg_catalog.to_regclass('auth.users');
  ids uuid[];
  col record;
  hits bigint;
  total bigint := 0;
begin
  if user_uuid is null
    or user_uuid !~ '^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$' then
    raise exception 'user_uuid: a lower-case uuid' using errcode = '22023';
  end if;
  select coalesce(array_agg(u.id), '{}') into ids
    from public.users u where u.supabase_user_id = user_uuid::uuid;
  total := pg_catalog.cardinality(ids);
  ids := ids || user_uuid::uuid;
  for col in
    select k.oid::regclass as tbl, a.attname as name
    from pg_catalog.pg_class k
    join pg_catalog.pg_attribute a on a.attrelid = k.oid and a.attnum > 0 and not a.attisdropped
    where k.relnamespace = 'public'::regnamespace and k.relkind in ('r', 'p')
      and not k.relispartition and a.atttypid = 'uuid'::regtype
      and (a.attname = 'user_id' or exists (
        select 1 from pg_catalog.pg_constraint f
        where auth_users is not null and f.conrelid = k.oid and f.contype = 'f'
          and f.confrelid = auth_users and a.attnum = any (f.conkey)))
  loop
    execute format('select count(*) from %s where %I = any ($1)', col.tbl, col.name)
      into hits using ids;
    total := total + hits;
  end loop;
  return total::integer;
end
$$;

-- Created functions are executable by public by default: take that back, then grant ops_read.
revoke all on function ops.account_exists(text) from public;
revoke all on function ops.user_rows(text) from public;
do $$
declare
  r text;
begin
  foreach r in array array['anon', 'authenticated', 'service_role'] loop
    if exists (select 1 from pg_catalog.pg_roles where rolname = r) then
      execute format('revoke all on schema ops from %I', r);
      execute format('revoke all on function ops.account_exists(text) from %I', r);
      execute format('revoke all on function ops.user_rows(text) from %I', r);
    end if;
  end loop;
end
$$;
do $$
begin
  if exists (select 1 from pg_catalog.pg_roles where rolname = 'ops_read') then
    grant usage on schema ops to ops_read;
    grant execute on function ops.account_exists(text) to ops_read;
    grant execute on function ops.user_rows(text) to ops_read;
  end if;
end
$$;
