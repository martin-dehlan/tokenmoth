---
paths:
  - "backend/migrations/**"
---

# Migration rules (loaded when you touch a migration)

Short form of the `supabase-app-backend` skill. Load the skill and its migrations reference before writing one.
Here migrations are sqlx files (`backend/migrations/NNNN_name.sql`), which the API applies itself at startup. The dashboard reads data through the Rust API, not from the tables.

- New file with the next number. Never edit, squash or re-baseline a migration that ran on prod.
- A new table gets `enable row level security`, its policies and its explicit `grant`s to the roles that need it, all in this same migration.
- Server-only table: RLS on, no client policy, grant to `service_role` only.
- A migration that `revoke`s re-grants, in the same file, what each role still needs; never a bulk revoke alone.
- Policies use `(select auth.uid())`. Every column a policy filters on has an index. Guests are `authenticated` too.
- `security definer` functions: `set search_path = ''`, schema-qualified names.
- Additive only: add columns nullable or with a constant default. Old client versions keep working; drop or rename in a later migration.
- Storage: an upload needs a SELECT policy as well as INSERT.
- No secrets, keys or real emails in a migration.
