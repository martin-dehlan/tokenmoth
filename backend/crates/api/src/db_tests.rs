//! Postgres integration tests.
//!
//! They need a disposable Postgres server: set `TOKENMOTH_TEST_DATABASE_URL`
//! (e.g. `postgres://postgres:postgres@localhost:55432/postgres`). Each test
//! creates its own fresh database on that server, so tests run in parallel and
//! never see each other's rows. Without the variable the tests print a skip
//! note and pass, so a plain `cargo test` keeps working with no database; under
//! CI (`CI` set) a missing variable is a hard failure so the suite can't
//! silently stop running.

use super::*;
use sqlx::migrate::Migrator;
use sqlx::postgres::PgConnectOptions;
use std::borrow::Cow;
use std::str::FromStr;

static MIGRATOR: Migrator = sqlx::migrate!("../../migrations");

/// A throwaway database on the test server. Call `drop_db` at the end of a
/// test; a panicking test leaks its database, which is fine on a disposable
/// server.
pub(crate) struct TestDb {
    pub pool: PgPool,
    admin: PgPool,
    name: String,
}

impl TestDb {
    pub async fn drop_db(self) {
        self.pool.close().await;
        let _ = sqlx::query(&format!("drop database if exists \"{}\"", self.name))
            .execute(&self.admin)
            .await;
    }
}

/// Fresh, empty database (no migrations run). `None` = no test server configured.
pub(crate) async fn empty_db() -> Option<TestDb> {
    let Ok(url) = std::env::var("TOKENMOTH_TEST_DATABASE_URL") else {
        if std::env::var_os("CI").is_some() {
            panic!("TOKENMOTH_TEST_DATABASE_URL must be set in CI");
        }
        eprintln!("skipping DB test: TOKENMOTH_TEST_DATABASE_URL not set");
        return None;
    };
    let admin_opts = PgConnectOptions::from_str(&url).expect("bad TOKENMOTH_TEST_DATABASE_URL");
    let admin = PgPoolOptions::new()
        .max_connections(2)
        .connect_with(admin_opts.clone())
        .await
        .expect("connect to test server");
    let name = format!("tm_test_{}", uuid::Uuid::new_v4().simple());
    sqlx::query(&format!("create database \"{name}\""))
        .execute(&admin)
        .await
        .expect("create test database");
    let pool = PgPoolOptions::new()
        .max_connections(4)
        .connect_with(admin_opts.database(&name))
        .await
        .expect("connect to test database");
    Some(TestDb { pool, admin, name })
}

/// Fresh database with every migration applied (what the API runs on start).
pub(crate) async fn migrated_db() -> Option<TestDb> {
    let db = empty_db().await?;
    MIGRATOR
        .run(&db.pool)
        .await
        .expect("migrations apply on a fresh database");
    Some(db)
}

/// Apply only the migrations up to and including `max_version`.
async fn migrate_up_to(pool: &PgPool, max_version: i64) {
    let partial = Migrator {
        migrations: Cow::Owned(
            MIGRATOR
                .iter()
                .filter(|m| m.version <= max_version)
                .cloned()
                .collect(),
        ),
        ..Migrator::DEFAULT
    };
    partial.run(pool).await.expect("partial migrations apply");
}

pub(crate) async fn insert_user(pool: &PgPool, email: &str) -> uuid::Uuid {
    sqlx::query_scalar("insert into users (email) values ($1) returning id")
        .bind(email)
        .fetch_one(pool)
        .await
        .expect("insert user")
}

/// One ingested session for `user` in `repo`, with `tokens` input tokens.
pub(crate) async fn insert_session(pool: &PgPool, user: uuid::Uuid, repo: &str, tokens: i64) {
    sqlx::query(
        "insert into token_logs (user_id, session_id, project_path, repo, input_tokens)
         values ($1, $2, $3, $3, $4)",
    )
    .bind(user)
    .bind(uuid::Uuid::new_v4().to_string())
    .bind(repo)
    .bind(tokens)
    .execute(pool)
    .await
    .expect("insert session");
}

// ---- #225: repo_aliases table + migration 0015 ------------------------------

#[tokio::test]
async fn migrations_apply_on_fresh_db_and_create_repo_aliases() {
    let Some(db) = migrated_db().await else {
        return;
    };

    let cols: Vec<(String, String, String)> = sqlx::query_as(
        "select column_name::text, data_type::text, is_nullable::text
           from information_schema.columns
          where table_name = 'repo_aliases' order by ordinal_position",
    )
    .fetch_all(&db.pool)
    .await
    .unwrap();
    let names: Vec<&str> = cols.iter().map(|c| c.0.as_str()).collect();
    assert_eq!(names, ["user_id", "repo", "group_name", "created_at"]);
    assert!(
        cols.iter().all(|c| c.2 == "NO"),
        "every column is NOT NULL: {cols:?}"
    );

    // Reverse-lookup index used to fold group members.
    let idx: Option<String> = sqlx::query_scalar(
        "select indexname::text from pg_indexes
          where tablename = 'repo_aliases' and indexname = 'idx_repo_aliases_group'",
    )
    .fetch_optional(&db.pool)
    .await
    .unwrap();
    assert!(idx.is_some());

    // CLAUDE.md invariant 6: every app table has RLS on (0016).
    let rls: bool =
        sqlx::query_scalar("select relrowsecurity from pg_class where relname = 'repo_aliases'")
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert!(rls, "repo_aliases must have row level security enabled");

    db.drop_db().await;
}

#[tokio::test]
async fn migration_0015_applies_on_top_of_0014_with_existing_rows() {
    let Some(db) = empty_db().await else { return };
    migrate_up_to(&db.pool, 14).await;

    // A database as it looked on prod before 0015: users + ingested sessions.
    let user = insert_user(&db.pool, "pre-0015@test.local").await;
    insert_session(&db.pool, user, "tokenmoth", 100).await;
    insert_session(&db.pool, user, "token-moth", 50).await;

    MIGRATOR
        .run(&db.pool)
        .await
        .expect("0015+ apply on top of 0014");

    // Expand-only: raw rows untouched, alias table starts empty.
    let repos: Vec<String> = sqlx::query_scalar("select repo from token_logs order by repo")
        .fetch_all(&db.pool)
        .await
        .unwrap();
    assert_eq!(repos, ["token-moth", "tokenmoth"]);
    let aliases: i64 = sqlx::query_scalar("select count(*) from repo_aliases")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(aliases, 0);

    db.drop_db().await;
}

#[tokio::test]
async fn repo_aliases_one_group_per_repo_and_cascades_on_user_delete() {
    let Some(db) = migrated_db().await else {
        return;
    };
    let user = insert_user(&db.pool, "alias@test.local").await;

    sqlx::query("insert into repo_aliases (user_id, repo, group_name) values ($1, 'token-moth', 'tokenmoth')")
        .bind(user)
        .execute(&db.pool)
        .await
        .unwrap();
    // PK (user_id, repo): the same source repo can't sit in a second group.
    let dup = sqlx::query(
        "insert into repo_aliases (user_id, repo, group_name) values ($1, 'token-moth', 'other')",
    )
    .bind(user)
    .execute(&db.pool)
    .await;
    assert!(dup.is_err(), "a repo maps to at most one group");

    // Account deletion removes the user's aliases with them.
    sqlx::query("delete from users where id = $1")
        .bind(user)
        .execute(&db.pool)
        .await
        .unwrap();
    let left: i64 = sqlx::query_scalar("select count(*) from repo_aliases")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(left, 0);

    db.drop_db().await;
}
