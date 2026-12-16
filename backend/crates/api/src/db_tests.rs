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
use sqlx::AssertSqlSafe;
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
        // `name` is generated in `empty_db`, never input.
        let sql = format!("drop database if exists \"{}\"", self.name);
        let _ = sqlx::query(AssertSqlSafe(sql)).execute(&self.admin).await;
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
    sqlx::query(AssertSqlSafe(format!("create database \"{name}\"")))
        .execute(&admin)
        .await
        .expect("create test database");
    // Statement cache off, as in `build_app`.
    let opts = admin_opts.database(&name).statement_cache_capacity(0);
    let pool = PgPoolOptions::new()
        .max_connections(4)
        .connect_with(opts)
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

// ---- HTTP helpers: drive the real router -----------------------------------

const TEST_JWT_SECRET: &str = "db-tests-jwt-secret";

/// AppState over a test pool. HS256 JWTs are verified with TEST_JWT_SECRET.
/// The session check is off: a plain test database has no `auth` schema. The
/// `session_check_*` tests turn it on over a stub `auth.sessions`.
pub(crate) fn app(pool: &PgPool) -> Router {
    app_with(pool, false)
}

fn app_with(pool: &PgPool, check_sessions: bool) -> Router {
    app_full(pool, check_sessions, None)
}

/// `app_with` plus the Supabase Auth admin API at `auth_url` (a `MockAuth`).
fn app_full(pool: &PgPool, check_sessions: bool, auth_url: Option<&str>) -> Router {
    // Every test sets the same value, so parallel tests can't disagree.
    std::env::set_var("SUPABASE_JWT_SECRET", TEST_JWT_SECRET);
    router(AppState {
        db: pool.clone(),
        rate: Arc::new(RateLimiter::per_minute(10_000.0)),
        jwks: Arc::new(Vec::new()),
        check_sessions,
        auth_admin: auth_url.map(|u| Arc::new(AuthAdmin::new(u, crate::tests::MOCK_KEY))),
    })
}

/// A web-dashboard JWT for a fresh Supabase identity.
pub(crate) fn web_jwt(email: &str) -> String {
    use jsonwebtoken::{encode, EncodingKey, Header};
    let claims = serde_json::json!({
        "sub": uuid::Uuid::new_v4().to_string(),
        "email": email,
        "aud": "authenticated",
        "exp": 9_999_999_999u64,
    });
    encode(
        &Header::new(jsonwebtoken::Algorithm::HS256),
        &claims,
        &EncodingKey::from_secret(TEST_JWT_SECRET.as_bytes()).unwrap(),
    )
    .unwrap()
}

/// Send one request; returns (status, parsed JSON body or Null).
pub(crate) async fn call(
    app: &Router,
    method: &str,
    uri: &str,
    token: Option<&str>,
    body: Option<serde_json::Value>,
) -> (StatusCode, serde_json::Value) {
    use tower::ServiceExt;
    let mut req = axum::http::Request::builder().method(method).uri(uri);
    if let Some(t) = token {
        req = req.header("authorization", format!("Bearer {t}"));
    }
    let req = match body {
        Some(b) => req
            .header("content-type", "application/json")
            .body(axum::body::Body::from(b.to_string())),
        None => req.body(axum::body::Body::empty()),
    }
    .unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .unwrap();
    let json = serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
    (status, json)
}

/// Resolve the local user id a JWT maps to (created on first authed call).
async fn user_for(app: &Router, pool: &PgPool, jwt: &str, email: &str) -> uuid::Uuid {
    let (s, _) = call(app, "GET", "/v1/me", Some(jwt), None).await;
    assert_eq!(s, StatusCode::OK);
    sqlx::query_scalar("select id from users where email = $1")
        .bind(email)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn alias(pool: &PgPool, user: uuid::Uuid, repo: &str, group: &str) {
    sqlx::query("insert into repo_aliases (user_id, repo, group_name) values ($1, $2, $3)")
        .bind(user)
        .bind(repo)
        .bind(group)
        .execute(pool)
        .await
        .unwrap();
}

fn repo_row<'a>(repos: &'a serde_json::Value, name: &str) -> Option<&'a serde_json::Value> {
    repos["repos"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["repo"] == name)
}

fn session_repos(v: &serde_json::Value) -> Vec<String> {
    let mut out: Vec<String> = v
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["repo"].as_str().unwrap().to_string())
        .collect();
    out.sort();
    out
}

// ---- #226: groups resolved at query time ------------------------------------

/// Fixture: raw repos `tokenmoth` (2 sessions), `token-moth` (1), `TokenMoth`
/// (1) and `other` (1). `token-moth` + `TokenMoth` alias into the group
/// `tokenmoth` (named after its own unaliased member).
async fn grouped_fixture() -> Option<(TestDb, Router, String)> {
    let db = migrated_db().await?;
    let app = app(&db.pool);
    let email = format!("{}@test.local", uuid::Uuid::new_v4().simple());
    let jwt = web_jwt(&email);
    let user = user_for(&app, &db.pool, &jwt, &email).await;
    insert_session(&db.pool, user, "tokenmoth", 100).await;
    insert_session(&db.pool, user, "tokenmoth", 100).await;
    insert_session(&db.pool, user, "token-moth", 10).await;
    insert_session(&db.pool, user, "TokenMoth", 1).await;
    insert_session(&db.pool, user, "other", 7).await;
    alias(&db.pool, user, "token-moth", "tokenmoth").await;
    alias(&db.pool, user, "TokenMoth", "tokenmoth").await;
    Some((db, app, jwt))
}

#[tokio::test]
async fn list_repos_folds_group_members_into_one_row() {
    let Some((db, app, jwt)) = grouped_fixture().await else {
        return;
    };

    let (s, v) = call(&app, "GET", "/v1/repos?since=all", Some(&jwt), None).await;
    assert_eq!(s, StatusCode::OK);
    let names: Vec<&str> = v["repos"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["repo"].as_str().unwrap())
        .collect();
    assert_eq!(
        names.len(),
        2,
        "one folded row + the unaliased repo: {names:?}"
    );

    let g = repo_row(&v, "tokenmoth").unwrap();
    assert_eq!(g["sessions"], 4);
    assert_eq!(g["input_tokens"], 211);
    // Unaliased repos behave exactly as before.
    let o = repo_row(&v, "other").unwrap();
    assert_eq!(o["sessions"], 1);
    assert_eq!(o["input_tokens"], 7);
    assert!(repo_row(&v, "token-moth").is_none());

    // The dashboard's repo block inherits the same fold.
    let (s, d) = call(&app, "GET", "/v1/dashboard?since=all", Some(&jwt), None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(repo_row(&d, "tokenmoth").unwrap()["sessions"], 4);
    assert!(repo_row(&d, "TokenMoth").is_none());

    db.drop_db().await;
}

#[tokio::test]
async fn group_series_and_sessions_return_union_of_members() {
    let Some((db, app, jwt)) = grouped_fixture().await else {
        return;
    };

    let (s, v) = call(
        &app,
        "GET",
        "/v1/repos/tokenmoth/series?since=all",
        Some(&jwt),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let sessions: i64 = v["points"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["sessions"].as_i64().unwrap())
        .sum();
    let input: i64 = v["points"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["input_tokens"].as_i64().unwrap())
        .sum();
    assert_eq!((sessions, input), (4, 211));

    let (s, v) = call(
        &app,
        "GET",
        "/v1/sessions?since=all&repo=tokenmoth",
        Some(&jwt),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(
        session_repos(&v),
        ["TokenMoth", "token-moth", "tokenmoth", "tokenmoth"]
    );

    // Unaliased repo: unchanged.
    let (_, v) = call(
        &app,
        "GET",
        "/v1/sessions?since=all&repo=other",
        Some(&jwt),
        None,
    )
    .await;
    assert_eq!(session_repos(&v), ["other"]);

    db.drop_db().await;
}

#[tokio::test]
async fn aliased_member_name_still_drills_down_to_its_own_rows() {
    // Session pages link to /repo/<raw repo>. A raw repo that sits in a group
    // must still show its own sessions there instead of an empty page.
    let Some((db, app, jwt)) = grouped_fixture().await else {
        return;
    };

    let (_, v) = call(
        &app,
        "GET",
        "/v1/sessions?since=all&repo=token-moth",
        Some(&jwt),
        None,
    )
    .await;
    assert_eq!(session_repos(&v), ["token-moth"]);

    let (_, v) = call(
        &app,
        "GET",
        "/v1/repos/token-moth/series?since=all",
        Some(&jwt),
        None,
    )
    .await;
    let input: i64 = v["points"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["input_tokens"].as_i64().unwrap())
        .sum();
    assert_eq!(input, 10);

    db.drop_db().await;
}

#[tokio::test]
async fn deleting_aliases_restores_the_split() {
    let Some((db, app, jwt)) = grouped_fixture().await else {
        return;
    };
    sqlx::query("delete from repo_aliases")
        .execute(&db.pool)
        .await
        .unwrap();

    let (_, v) = call(&app, "GET", "/v1/repos?since=all", Some(&jwt), None).await;
    assert_eq!(v["repos"].as_array().unwrap().len(), 4);
    assert_eq!(repo_row(&v, "tokenmoth").unwrap()["sessions"], 2);
    assert_eq!(repo_row(&v, "token-moth").unwrap()["sessions"], 1);

    db.drop_db().await;
}

#[tokio::test]
async fn groups_are_per_user() {
    let Some((db, app, _jwt)) = grouped_fixture().await else {
        return;
    };
    // A second user with the same raw repo names sees no fold.
    let email = format!("{}@test.local", uuid::Uuid::new_v4().simple());
    let jwt2 = web_jwt(&email);
    let u2 = user_for(&app, &db.pool, &jwt2, &email).await;
    insert_session(&db.pool, u2, "tokenmoth", 1).await;
    insert_session(&db.pool, u2, "token-moth", 1).await;

    let (_, v) = call(&app, "GET", "/v1/repos?since=all", Some(&jwt2), None).await;
    assert_eq!(v["repos"].as_array().unwrap().len(), 2);

    db.drop_db().await;
}

#[tokio::test]
async fn group_named_like_a_repo_in_another_group_does_not_double_count() {
    // State POST /v1/repo-groups now refuses, but rows written before that
    // guard may exist: group `moth` holds raw `token-moth`, and a second group
    // is itself named `token-moth` (holding `TokenMoth`).
    let Some((db, app, jwt)) = grouped_fixture().await else {
        return;
    };
    let user: uuid::Uuid = sqlx::query_scalar("select user_id from repo_aliases limit 1")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    sqlx::query("delete from repo_aliases")
        .execute(&db.pool)
        .await
        .unwrap();
    alias(&db.pool, user, "token-moth", "moth").await;
    alias(&db.pool, user, "TokenMoth", "token-moth").await;

    // /repo/token-moth is the GROUP: only TokenMoth's session, not raw token-moth's
    // (which already counts under `moth`).
    let (_, v) = call(
        &app,
        "GET",
        "/v1/sessions?since=all&repo=token-moth",
        Some(&jwt),
        None,
    )
    .await;
    assert_eq!(session_repos(&v), ["TokenMoth"]);
    let (_, v) = call(
        &app,
        "GET",
        "/v1/repos/token-moth/series?since=all",
        Some(&jwt),
        None,
    )
    .await;
    let input: i64 = v["points"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["input_tokens"].as_i64().unwrap())
        .sum();
    assert_eq!(input, 1);

    db.drop_db().await;
}

// ---- #227: /v1/repo-groups CRUD ----------------------------------------------

/// A user reachable by BOTH auth schemes: a CLI api key and a web JWT (the JWT
/// links to the same user by email). Has sessions in three raw repos.
async fn crud_fixture() -> Option<(TestDb, Router, String, String)> {
    let db = migrated_db().await?;
    let app = app(&db.pool);
    let email = format!("{}@test.local", uuid::Uuid::new_v4().simple());
    let key = format!("tm_test_{}", uuid::Uuid::new_v4().simple());
    bootstrap_key(&db.pool, &key, &email).await.unwrap();
    let jwt = web_jwt(&email);
    let user = user_for(&app, &db.pool, &jwt, &email).await;
    for repo in ["tokenmoth", "token-moth", "TokenMoth"] {
        insert_session(&db.pool, user, repo, 10).await;
    }
    Some((db, app, key, jwt))
}

fn groups(v: &serde_json::Value) -> Vec<(String, Vec<String>)> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|g| {
            let members = g["members"]
                .as_array()
                .unwrap()
                .iter()
                .map(|m| m.as_str().unwrap().to_string())
                .collect();
            (g["group"].as_str().unwrap().to_string(), members)
        })
        .collect()
}

#[tokio::test]
async fn repo_groups_round_trip_with_cli_key() {
    let Some((db, app, key, jwt)) = crud_fixture().await else {
        return;
    };
    let merge = serde_json::json!({ "group": "tokenmoth", "repos": ["token-moth", " TokenMoth ", "tokenmoth"] });

    let (s, _) = call(
        &app,
        "POST",
        "/v1/repo-groups",
        Some(&key),
        Some(merge.clone()),
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (s, v) = call(&app, "GET", "/v1/repo-groups", Some(&key), None).await;
    assert_eq!(s, StatusCode::OK);
    // Trimmed; the self-map (`tokenmoth` → `tokenmoth`) is skipped.
    assert_eq!(
        groups(&v),
        [(
            "tokenmoth".to_string(),
            vec!["TokenMoth".to_string(), "token-moth".to_string()]
        )]
    );

    // /v1/repos folds them for the web user (same account).
    let (_, r) = call(&app, "GET", "/v1/repos?since=all", Some(&jwt), None).await;
    assert_eq!(r["repos"].as_array().unwrap().len(), 1);
    assert_eq!(repo_row(&r, "tokenmoth").unwrap()["sessions"], 3);

    // Idempotent: re-merging the same set changes nothing.
    let (s, _) = call(&app, "POST", "/v1/repo-groups", Some(&key), Some(merge)).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (_, v2) = call(&app, "GET", "/v1/repo-groups", Some(&key), None).await;
    assert_eq!(v, v2);

    // DELETE restores the split.
    let (s, _) = call(
        &app,
        "DELETE",
        "/v1/repo-groups/tokenmoth",
        Some(&key),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (_, v) = call(&app, "GET", "/v1/repo-groups", Some(&key), None).await;
    assert!(groups(&v).is_empty());
    let (_, r) = call(&app, "GET", "/v1/repos?since=all", Some(&jwt), None).await;
    assert_eq!(r["repos"].as_array().unwrap().len(), 3);

    // Deleting again: nothing there.
    let (s, _) = call(
        &app,
        "DELETE",
        "/v1/repo-groups/tokenmoth",
        Some(&key),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);

    db.drop_db().await;
}

#[tokio::test]
async fn repo_groups_work_with_web_jwt_and_pull_one_member() {
    let Some((db, app, _key, jwt)) = crud_fixture().await else {
        return;
    };
    let merge =
        serde_json::json!({ "group": "moth", "repos": ["tokenmoth", "token-moth", "TokenMoth"] });
    let (s, _) = call(&app, "POST", "/v1/repo-groups", Some(&jwt), Some(merge)).await;
    assert_eq!(s, StatusCode::NO_CONTENT);

    // Group names are URL-encoded path segments.
    let (s, _) = call(
        &app,
        "DELETE",
        "/v1/repo-groups/moth?member=TokenMoth",
        Some(&jwt),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (_, v) = call(&app, "GET", "/v1/repo-groups", Some(&jwt), None).await;
    assert_eq!(
        groups(&v),
        [(
            "moth".to_string(),
            vec!["token-moth".to_string(), "tokenmoth".to_string()]
        )]
    );

    let (_, r) = call(&app, "GET", "/v1/repos?since=all", Some(&jwt), None).await;
    assert_eq!(repo_row(&r, "moth").unwrap()["sessions"], 2);
    assert_eq!(repo_row(&r, "TokenMoth").unwrap()["sessions"], 1);

    db.drop_db().await;
}

#[tokio::test]
async fn repo_groups_reject_unauthenticated() {
    let Some((db, app, _key, _jwt)) = crud_fixture().await else {
        return;
    };
    let body = serde_json::json!({ "group": "g", "repos": ["a"] });
    for (method, uri, token) in [
        ("GET", "/v1/repo-groups", None),
        ("GET", "/v1/repo-groups", Some("tm_not_a_real_key")),
        ("GET", "/v1/repo-groups/suggestions", None),
        (
            "GET",
            "/v1/repo-groups/suggestions",
            Some("tm_not_a_real_key"),
        ),
        ("POST", "/v1/repo-groups", None),
        ("POST", "/v1/repo-groups", Some("tm_not_a_real_key")),
        ("DELETE", "/v1/repo-groups/g", None),
        ("DELETE", "/v1/repo-groups/g", Some("tm_not_a_real_key")),
    ] {
        let b = (method == "POST").then(|| body.clone());
        let (s, _) = call(&app, method, uri, token, b).await;
        assert_eq!(s, StatusCode::UNAUTHORIZED, "{method} {uri} with {token:?}");
    }
    let n: i64 = sqlx::query_scalar("select count(*) from repo_aliases")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(n, 0);
    db.drop_db().await;
}

#[tokio::test]
async fn repo_groups_validate_names_and_block_chains() {
    let Some((db, app, key, _jwt)) = crud_fixture().await else {
        return;
    };
    let post = |group: &str, repos: &[&str]| serde_json::json!({ "group": group, "repos": repos });

    for bad in [
        post("", &["a"]),
        post("   ", &["a"]),
        post("g", &[]),
        post("g", &["  ", "g"]),
        post("a/b", &["a"]),
        post("..", &["a"]),
        post("g", &["C:"]),
        post("g\tx", &["a"]),
        post(&"x".repeat(101), &["a"]),
        post("g", &[&"r".repeat(256)]),
        post("g", &["x\ny"]),
    ] {
        let (s, _) = call(
            &app,
            "POST",
            "/v1/repo-groups",
            Some(&key),
            Some(bad.clone()),
        )
        .await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{bad}");
    }
    // The 400 never echoes the rejected value.
    let (_, msg) = call(
        &app,
        "POST",
        "/v1/repo-groups",
        Some(&key),
        Some(post("g", &["sec\u{7}ret"])),
    )
    .await;
    assert!(!msg.to_string().contains("sec"), "{msg}");

    // Repo names are capped at the filesystem's NAME_MAX (255), not the group
    // limit: every basename ingest can produce stays groupable.
    let long = "r".repeat(255);
    let (s, _) = call(
        &app,
        "POST",
        "/v1/repo-groups",
        Some(&key),
        Some(post("long", &[&long])),
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (s, _) = call(
        &app,
        "DELETE",
        "/v1/repo-groups/%20long%20",
        Some(&key),
        None,
    )
    .await;
    assert_eq!(
        s,
        StatusCode::NO_CONTENT,
        "DELETE trims the group name like POST"
    );

    let too_many: Vec<String> = (0..101).map(|i| format!("r{i}")).collect();
    let (s, _) = call(
        &app,
        "POST",
        "/v1/repo-groups",
        Some(&key),
        Some(serde_json::json!({ "group": "g", "repos": too_many })),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);

    let (s, _) = call(
        &app,
        "POST",
        "/v1/repo-groups",
        Some(&key),
        Some(post("moth", &["token-moth"])),
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    // A repo that is already a group name can't join another group.
    let (s, _) = call(
        &app,
        "POST",
        "/v1/repo-groups",
        Some(&key),
        Some(post("other", &["moth"])),
    )
    .await;
    assert_eq!(s, StatusCode::CONFLICT);
    // A group can't be named after a repo that sits in a different group.
    let (s, _) = call(
        &app,
        "POST",
        "/v1/repo-groups",
        Some(&key),
        Some(post("token-moth", &["TokenMoth"])),
    )
    .await;
    assert_eq!(s, StatusCode::CONFLICT);
    // Adding to an existing group under its own name is fine.
    let (s, _) = call(
        &app,
        "POST",
        "/v1/repo-groups",
        Some(&key),
        Some(post("moth", &["TokenMoth"])),
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT);

    let (_, v) = call(&app, "GET", "/v1/repo-groups", Some(&key), None).await;
    assert_eq!(
        groups(&v),
        [(
            "moth".to_string(),
            vec!["TokenMoth".to_string(), "token-moth".to_string()]
        )]
    );
    db.drop_db().await;
}

// ---- #230: GET /v1/repo-groups/suggestions -----------------------------------

#[tokio::test]
async fn suggestions_are_read_only_per_user_and_applied_by_a_normal_merge() {
    let Some((db, app, key, jwt)) = crud_fixture().await else {
        return;
    };
    let user: uuid::Uuid = sqlx::query_scalar("select user_id from token_logs limit 1")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    for repo in ["token-moth", "unknown", "Unknown", "other"] {
        insert_session(&db.pool, user, repo, 10).await;
    }
    // Another account's spelling never shows up.
    let stranger = insert_user(&db.pool, "stranger@test.local").await;
    insert_session(&db.pool, stranger, "TOKENMOTH", 10).await;

    let uri = "/v1/repo-groups/suggestions";
    let (s, v) = call(&app, "GET", uri, Some(&key), None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(
        v,
        serde_json::json!([{
            "proposed_group": "token-moth",
            "members": ["token-moth", "TokenMoth", "tokenmoth"],
            "reason": REASON_SAME_NAME,
        }])
    );
    let (s, web) = call(&app, "GET", uri, Some(&jwt), None).await;
    assert_eq!((s, &web), (StatusCode::OK, &v));
    let n: i64 = sqlx::query_scalar("select count(*) from repo_aliases")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(n, 0, "reading suggestions stores nothing");

    let merge = serde_json::json!({ "group": v[0]["proposed_group"], "repos": v[0]["members"] });
    let (s, _) = call(&app, "POST", "/v1/repo-groups", Some(&key), Some(merge)).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (_, v) = call(&app, "GET", uri, Some(&key), None).await;
    assert_eq!(v, serde_json::json!([]), "grouped repos are not suggested");

    // A new spelling joins the group that already covers the name.
    insert_session(&db.pool, user, "token_moth", 10).await;
    let (_, v) = call(&app, "GET", uri, Some(&key), None).await;
    assert_eq!(v[0]["proposed_group"], "token-moth");
    assert_eq!(v[0]["members"], serde_json::json!(["token_moth"]));
    db.drop_db().await;
}

#[tokio::test]
async fn a_group_named_suggestions_can_still_be_deleted() {
    let Some((db, app, key, _jwt)) = crud_fixture().await else {
        return;
    };
    let uri = "/v1/repo-groups/suggestions";
    let body = serde_json::json!({ "group": "suggestions", "repos": ["tokenmoth", "token-moth"] });
    let (s, _) = call(&app, "POST", "/v1/repo-groups", Some(&key), Some(body)).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let member = format!("{uri}?member=tokenmoth");
    let (s, _) = call(&app, "DELETE", &member, Some(&key), None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (_, v) = call(&app, "GET", "/v1/repo-groups", Some(&key), None).await;
    assert_eq!(
        groups(&v),
        [("suggestions".to_string(), vec!["token-moth".to_string()])]
    );
    let (s, _) = call(&app, "DELETE", uri, Some(&key), None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (s, _) = call(&app, "DELETE", uri, Some(&key), None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    db.drop_db().await;
}

#[tokio::test]
async fn repo_groups_are_isolated_between_users() {
    // User A: CLI key + web JWT, sessions in tokenmoth / token-moth / TokenMoth.
    let Some((db, app, key_a, jwt_a)) = crud_fixture().await else {
        return;
    };
    // User B: same raw repo names, own key + JWT.
    let email_b = format!("{}@test.local", uuid::Uuid::new_v4().simple());
    let key_b = format!("tm_test_{}", uuid::Uuid::new_v4().simple());
    bootstrap_key(&db.pool, &key_b, &email_b).await.unwrap();
    let jwt_b = web_jwt(&email_b);
    let user_b = user_for(&app, &db.pool, &jwt_b, &email_b).await;
    insert_session(&db.pool, user_b, "token-moth", 1).await;
    insert_session(&db.pool, user_b, "moth", 1).await;

    let merge_a =
        serde_json::json!({ "group": "moth", "repos": ["tokenmoth", "token-moth", "TokenMoth"] });
    let (s, _) = call(&app, "POST", "/v1/repo-groups", Some(&key_a), Some(merge_a)).await;
    assert_eq!(s, StatusCode::NO_CONTENT);

    // B can't see A's groups, by key or JWT.
    for t in [&key_b, &jwt_b] {
        let (s, v) = call(&app, "GET", "/v1/repo-groups", Some(t), None).await;
        assert_eq!(s, StatusCode::OK);
        assert!(groups(&v).is_empty(), "{v}");
    }
    // B can't delete A's group or pull a member out of it: 404, and A's group stays.
    for uri in [
        "/v1/repo-groups/moth",
        "/v1/repo-groups/moth?member=token-moth",
    ] {
        let (s, _) = call(&app, "DELETE", uri, Some(&key_b), None).await;
        assert_eq!(s, StatusCode::NOT_FOUND, "{uri}");
    }
    let (_, v) = call(&app, "GET", "/v1/repo-groups", Some(&key_a), None).await;
    assert_eq!(groups(&v)[0].1.len(), 3);

    // A's group names don't trip B's chain guards: B may use `moth` as a member
    // and `token-moth` as a group name (both clash only inside A's account).
    let merge_b = serde_json::json!({ "group": "token-moth", "repos": ["moth"] });
    let (s, _) = call(&app, "POST", "/v1/repo-groups", Some(&jwt_b), Some(merge_b)).await;
    assert_eq!(s, StatusCode::NO_CONTENT);

    // Totals never cross: B sees only B's 2 sessions, folded by B's own group;
    // A still sees A's 3 under `moth`.
    let (_, rb) = call(&app, "GET", "/v1/repos?since=all", Some(&jwt_b), None).await;
    assert_eq!(rb["repos"].as_array().unwrap().len(), 1);
    assert_eq!(repo_row(&rb, "token-moth").unwrap()["sessions"], 2);
    let (_, sb) = call(
        &app,
        "GET",
        "/v1/sessions?since=all&repo=moth",
        Some(&jwt_b),
        None,
    )
    .await;
    assert_eq!(
        session_repos(&sb),
        ["moth"],
        "B's drill-down never returns A's rows"
    );
    let (_, ra) = call(&app, "GET", "/v1/repos?since=all", Some(&jwt_a), None).await;
    assert_eq!(ra["repos"].as_array().unwrap().len(), 1);
    assert_eq!(repo_row(&ra, "moth").unwrap()["sessions"], 3);

    db.drop_db().await;
}

// ---- Session check (#294): a JWT whose Supabase session is gone is refused ---

/// The columns of Supabase's `auth.sessions` that the session check reads.
async fn auth_sessions_stub(pool: &PgPool) {
    for q in [
        "create schema if not exists auth",
        "create table auth.sessions (id uuid primary key, user_id uuid not null, not_after timestamptz)",
    ] {
        sqlx::query(q).execute(pool).await.unwrap();
    }
}

async fn add_session(
    pool: &PgPool,
    sid: uuid::Uuid,
    uid: uuid::Uuid,
    not_after: Option<DateTime<Utc>>,
) {
    sqlx::query("insert into auth.sessions (id, user_id, not_after) values ($1, $2, $3)")
        .bind(sid)
        .bind(uid)
        .bind(not_after)
        .execute(pool)
        .await
        .unwrap();
}

/// A dashboard JWT for Supabase user `sub`, with `session_id` set to `sid`
/// (a JSON value, so a test can send a malformed one) or left out.
fn session_jwt(sub: uuid::Uuid, sid: Option<serde_json::Value>) -> String {
    use jsonwebtoken::{encode, EncodingKey, Header};
    let mut claims = serde_json::json!({
        "sub": sub.to_string(),
        "aud": "authenticated",
        "exp": 9_999_999_999u64,
    });
    if let Some(sid) = sid {
        claims["session_id"] = sid;
    }
    encode(
        &Header::new(jsonwebtoken::Algorithm::HS256),
        &claims,
        &EncodingKey::from_secret(TEST_JWT_SECRET.as_bytes()).unwrap(),
    )
    .unwrap()
}

#[tokio::test]
async fn session_check_rejects_a_revoked_session() {
    let Some(db) = migrated_db().await else {
        return;
    };
    auth_sessions_stub(&db.pool).await;
    let app = app_with(&db.pool, true);
    let (uid, sid) = (uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
    add_session(&db.pool, sid, uid, None).await;
    let jwt = session_jwt(uid, Some(serde_json::json!(sid.to_string())));

    for uri in ["/v1/me", "/v1/repos?since=all"] {
        let (s, _) = call(&app, "GET", uri, Some(&jwt), None).await;
        assert_eq!(s, StatusCode::OK, "{uri} with a live session");
    }

    // Sign-out everywhere / admin revoke: Supabase deletes the session row.
    sqlx::query("delete from auth.sessions where id = $1")
        .bind(sid)
        .execute(&db.pool)
        .await
        .unwrap();
    for uri in ["/v1/me", "/v1/repos?since=all", "/v1/repo-groups"] {
        let (s, _) = call(&app, "GET", uri, Some(&jwt), None).await;
        assert_eq!(s, StatusCode::UNAUTHORIZED, "{uri} after the revoke");
    }
    db.drop_db().await;
}

#[tokio::test]
async fn session_check_rejects_tokens_without_a_live_session_of_their_user() {
    let Some(db) = migrated_db().await else {
        return;
    };
    auth_sessions_stub(&db.pool).await;
    let app = app_with(&db.pool, true);
    let uid = uuid::Uuid::new_v4();
    let (other_users, expired) = (uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
    add_session(&db.pool, other_users, uuid::Uuid::new_v4(), None).await;
    add_session(
        &db.pool,
        expired,
        uid,
        Some(Utc::now() - Duration::minutes(1)),
    )
    .await;

    for (case, sid) in [
        ("no session_id claim", None),
        (
            "malformed session_id",
            Some(serde_json::json!("not-a-uuid")),
        ),
        (
            "unknown session",
            Some(serde_json::json!(uuid::Uuid::new_v4().to_string())),
        ),
        (
            "another user's session",
            Some(serde_json::json!(other_users.to_string())),
        ),
        (
            "session past not_after",
            Some(serde_json::json!(expired.to_string())),
        ),
    ] {
        let (s, body) = call(&app, "GET", "/v1/me", Some(&session_jwt(uid, sid)), None).await;
        assert_eq!(s, StatusCode::UNAUTHORIZED, "{case}");
        assert_eq!(body, serde_json::Value::Null, "{case}: plain-text body");
    }
    // None of them created a local user.
    let n: i64 = sqlx::query_scalar("select count(*) from users")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(n, 0);
    db.drop_db().await;
}

#[tokio::test]
async fn session_check_startup_probe_needs_auth_sessions() {
    let Some(db) = migrated_db().await else {
        return;
    };
    assert!(sessions_readable(&db.pool).await.is_err(), "no auth schema");
    auth_sessions_stub(&db.pool).await;
    assert!(sessions_readable(&db.pool).await.is_ok(), "stub present");
    db.drop_db().await;
}

#[tokio::test]
async fn session_check_db_error_is_500_not_401() {
    let Some(db) = migrated_db().await else {
        return;
    };
    auth_sessions_stub(&db.pool).await;
    let app = app_with(&db.pool, true);
    let (uid, sid) = (uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
    add_session(&db.pool, sid, uid, None).await;
    let jwt = session_jwt(uid, Some(serde_json::json!(sid.to_string())));
    sqlx::query("drop table auth.sessions")
        .execute(&db.pool)
        .await
        .unwrap();
    // Through auth_supabase_user and through auth_any (repo groups): a failed
    // check is an outage, never a signed-out user; the body is fixed text.
    for uri in ["/v1/me", "/v1/repo-groups"] {
        let (s, _) = call(&app, "GET", uri, Some(&jwt), None).await;
        assert_eq!(s, StatusCode::INTERNAL_SERVER_ERROR, "{uri}");
    }
    db.drop_db().await;
}

// ---- #287: a rejected JWT answers with fixed text ---------------------------

#[tokio::test]
async fn rejected_jwt_body_has_no_library_text() {
    use jsonwebtoken::{encode, Algorithm, EncodingKey, Header};
    use tower::ServiceExt;

    // The token is refused before any query, so the pool never connects and
    // this test runs without a test server.
    let pool = PgPoolOptions::new()
        .connect_lazy("postgres://unused@localhost/unused")
        .unwrap();
    let app = app(&pool);
    let jwt = |alg: Algorithm, aud: &str, exp: u64, secret: &str| {
        let claims = serde_json::json!({
            "sub": uuid::Uuid::new_v4().to_string(),
            "aud": aud,
            "exp": exp,
        });
        encode(
            &Header::new(alg),
            &claims,
            &EncodingKey::from_secret(secret.as_bytes()).unwrap(),
        )
        .unwrap()
    };
    let far = 9_999_999_999u64;

    for (case, token) in [
        (
            "expired",
            jwt(Algorithm::HS256, "authenticated", 1, TEST_JWT_SECRET),
        ),
        (
            "wrong signature",
            jwt(Algorithm::HS256, "authenticated", far, "other-secret"),
        ),
        (
            "wrong audience",
            jwt(Algorithm::HS256, "anon", far, TEST_JWT_SECRET),
        ),
        (
            "unsupported algorithm",
            jwt(Algorithm::HS384, "authenticated", far, TEST_JWT_SECRET),
        ),
        ("malformed JWT", "not.a.jwt".to_string()),
        ("not a JWT", "garbage".to_string()),
    ] {
        let req = axum::http::Request::builder()
            .uri("/v1/me")
            .header("authorization", format!("Bearer {token}"))
            .body(axum::body::Body::empty())
            .unwrap();
        let res = app.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED, "{case}");
        let body = axum::body::to_bytes(res.into_body(), 1 << 20)
            .await
            .unwrap();
        assert_eq!(&body[..], b"invalid token", "{case}");
    }
}

// ---- Deletion check (0017, #304): ops checks a session runs through ops-read ----

/// Run one ops check the way the ops-read function does: read only, as ops_read.
async fn ops_check<T>(pool: &PgPool, name: &str, arg: &str) -> Result<T, sqlx::Error>
where
    T: for<'r> sqlx::Decode<'r, sqlx::Postgres> + sqlx::Type<sqlx::Postgres> + Send + Unpin,
{
    let mut tx = pool.begin().await?;
    sqlx::query("set transaction read only")
        .execute(&mut *tx)
        .await?;
    sqlx::query("set local role ops_read")
        .execute(&mut *tx)
        .await?;
    // `name` is a fixed literal of the calling test, never input.
    let sql = format!("select ops.{name}($1::text)");
    let v = sqlx::query_scalar(AssertSqlSafe(sql))
        .bind(arg)
        .fetch_one(&mut *tx)
        .await?;
    tx.rollback().await?;
    Ok(v)
}

#[tokio::test]
async fn ops_checks_are_executable_by_ops_read_only() {
    let Some(db) = migrated_db().await else {
        return;
    };
    // grantee 0 = PUBLIC in an ACL entry.
    let (public_grants, ops_read_grants): (i64, i64) = sqlx::query_as(
        "select count(*) filter (where a.grantee = 0),
                count(*) filter (where a.grantee = 'ops_read'::regrole and a.privilege_type = 'EXECUTE')
         from pg_proc p, aclexplode(p.proacl) a
         where p.pronamespace = 'ops'::regnamespace",
    )
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(public_grants, 0, "no ops function is executable by PUBLIC");
    assert_eq!(ops_read_grants, 2, "ops_read may run both checks");
    let rolcanlogin: bool =
        sqlx::query_scalar("select rolcanlogin from pg_roles where rolname = 'ops_read'")
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert!(!rolcanlogin, "ops_read is nologin");
    db.drop_db().await;
}

#[tokio::test]
async fn ops_user_rows_counts_an_accounts_rows_until_it_is_deleted() {
    let Some(db) = migrated_db().await else {
        return;
    };
    let app = app(&db.pool);
    let sub = uuid::Uuid::new_v4();
    let jwt = session_jwt(sub, None);
    let (s, _) = call(&app, "GET", "/v1/me", Some(&jwt), None).await;
    assert_eq!(s, StatusCode::OK);
    let user: uuid::Uuid = sqlx::query_scalar("select id from users where supabase_user_id = $1")
        .bind(sub)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    alias(&db.pool, user, "a", "g").await;
    alias(&db.pool, user, "b", "g").await;
    // Another account's rows never count.
    let other = session_jwt(uuid::Uuid::new_v4(), None);
    let (s, _) = call(&app, "GET", "/v1/me", Some(&other), None).await;
    assert_eq!(s, StatusCode::OK);

    let arg = sub.to_string();
    let before: i32 = ops_check(&db.pool, "user_rows", &arg).await.unwrap();
    assert_eq!(before, 3, "the users row and two repo_aliases rows");

    let (s, _) = call(&app, "DELETE", "/v1/me", Some(&jwt), None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let after: i32 = ops_check(&db.pool, "user_rows", &arg).await.unwrap();
    assert_eq!(after, 0);

    let bad = ops_check::<i32>(&db.pool, "user_rows", &arg.to_uppercase()).await;
    let err = bad.unwrap_err().into_database_error().unwrap();
    let code = err.code();
    assert_eq!(code.as_deref(), Some("22023"), "upper-case uuid refused");
    db.drop_db().await;
}

#[tokio::test]
async fn ops_account_exists_matches_the_trimmed_lower_case_email_hash() {
    let Some(db) = migrated_db().await else {
        return;
    };
    for q in [
        "create schema if not exists auth",
        "create table auth.users (id uuid primary key, email text)",
        "insert into auth.users values (gen_random_uuid(), ' Moth@Example.com ')",
    ] {
        sqlx::query(q).execute(&db.pool).await.unwrap();
    }
    let hash = hex_lower(&Sha256::digest(b"moth@example.com"));
    let found: bool = ops_check(&db.pool, "account_exists", &hash).await.unwrap();
    assert!(found);
    let none = hex_lower(&Sha256::digest(b"other@example.com"));
    let found: bool = ops_check(&db.pool, "account_exists", &none).await.unwrap();
    assert!(!found);

    sqlx::query("delete from auth.users")
        .execute(&db.pool)
        .await
        .unwrap();
    let found: bool = ops_check(&db.pool, "account_exists", &hash).await.unwrap();
    assert!(!found, "gone after the auth user is deleted");

    let bad = ops_check::<bool>(&db.pool, "account_exists", "moth@example.com").await;
    let err = bad.unwrap_err().into_database_error().unwrap();
    let code = err.code();
    assert_eq!(code.as_deref(), Some("22023"), "a raw address is refused");
    db.drop_db().await;
}

/// A self-hosted server may run the migrations as a role that is not named
/// postgres and cannot create roles: 0017 must still apply, so the API starts.
#[tokio::test]
async fn migrations_apply_as_an_owner_that_cannot_create_roles() {
    let Some(db) = empty_db().await else {
        return;
    };
    // Generated here, never input.
    let owner = format!("tm_owner_{}", uuid::Uuid::new_v4().simple());
    for q in [
        format!("create role \"{owner}\" nologin nocreaterole"),
        // A test server whose admin is not a superuser (Supabase) needs this for `set role`.
        format!("grant \"{owner}\" to current_user"),
        format!("grant create on database \"{}\" to \"{owner}\"", db.name),
        format!("grant all on schema public to \"{owner}\""),
    ] {
        sqlx::query(AssertSqlSafe(q))
            .execute(&db.pool)
            .await
            .unwrap();
    }
    let set_role = format!("set role \"{owner}\"");
    let pool = PgPoolOptions::new()
        .max_connections(1)
        .after_connect(move |conn, _| {
            let q = set_role.clone();
            Box::pin(async move {
                sqlx::query(AssertSqlSafe(q)).execute(conn).await?;
                Ok(())
            })
        })
        .connect_with(db.pool.connect_options().as_ref().clone())
        .await
        .unwrap();
    MIGRATOR
        .run(&pool)
        .await
        .expect("migrations apply as a role without CREATEROLE");
    let ops_owner: String = sqlx::query_scalar(
        "select pg_get_userbyid(proowner)::text from pg_proc where proname = 'user_rows'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(ops_owner, owner);
    pool.close().await;
    let admin = db.admin.clone();
    db.drop_db().await;
    let _ = sqlx::query(AssertSqlSafe(format!("drop role if exists \"{owner}\"")))
        .execute(&admin)
        .await;
}

// ---- #345: usage summary for the operator ----------------------------------

/// The one row of ops.usage_summary as JSON, the way ops-read returns it.
async fn usage_summary(pool: &PgPool) -> serde_json::Value {
    sqlx::query_scalar("select to_jsonb(s) from ops.usage_summary s")
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn usage_summary_returns_totals_only() {
    let Some(db) = migrated_db().await else {
        return;
    };
    assert_eq!(
        usage_summary(&db.pool).await,
        serde_json::json!({
            "active_accounts_7d": 0, "active_accounts_30d": 0,
            "sessions_7d": 0, "sessions_30d": 0, "sessions_total": 0,
            "cli_versions_30d": [],
            "accounts_with_budget": 0, "accounts_with_repo_groups": 0,
        }),
        "an empty database gives zeros, not nulls"
    );

    let a = insert_user(&db.pool, "a@test.local").await;
    let b = insert_user(&db.pool, "b@test.local").await;
    let c = insert_user(&db.pool, "c@test.local").await;
    let d = insert_user(&db.pool, "d@test.local").await;
    // user, received days ago, ended days ago, version
    for (user, created, ended, version) in [
        (a, 1, 1, Some("9.0.1")),
        (a, 2, 2, Some("9.0.1")),
        (a, 20, 20, Some("9.0.0")),
        (b, 20, 20, Some("9.0.0")),
        (c, 1, 90, None),    // a backfill: an old session received yesterday
        (c, 90, 3, None),    // an old session that was resumed and reported again
        (d, 40, 40, None),   // not active any more
        (d, 40, -300, None), // a client clock in the future
    ] {
        sqlx::query(
            "insert into token_logs
               (user_id, session_id, project_path, repo, created_at, ended_at, cli_version)
             values ($1, $2, 'secret-repo', 'secret-repo',
                     now() - make_interval(days => $3), now() - make_interval(days => $4), $5)",
        )
        .bind(user)
        .bind(uuid::Uuid::new_v4().to_string())
        .bind(created)
        .bind(ended)
        .bind(version)
        .execute(&db.pool)
        .await
        .unwrap();
    }
    // a chose a budget, b turned it off, c and d never touched the default.
    for (user, budget) in [(a, 120.0), (b, 0.0)] {
        sqlx::query("update users set budget_usd = $1 where id = $2")
            .bind(budget)
            .bind(user)
            .execute(&db.pool)
            .await
            .unwrap();
    }
    alias(&db.pool, b, "x", "g").await;
    alias(&db.pool, b, "y", "g").await;

    // The whole row is compared, so a column added later has to be looked at here.
    assert_eq!(
        usage_summary(&db.pool).await,
        serde_json::json!({
            "active_accounts_7d": 2, "active_accounts_30d": 3,
            "sessions_7d": 3, "sessions_30d": 5, "sessions_total": 8,
            "cli_versions_30d": [
                { "version": "9.0.0", "accounts": 2, "sessions": 2 },
                { "version": "9.0.1", "accounts": 1, "sessions": 2 },
                { "version": "unknown", "accounts": 1, "sessions": 1 },
            ],
            "accounts_with_budget": 1, "accounts_with_repo_groups": 1,
        })
    );
    db.drop_db().await;
}

/// Supabase's roles for the public API (`anon`) and signed-in users
/// (`authenticated`) are refused, even where default privileges would have
/// granted them every new view.
#[tokio::test]
async fn usage_summary_is_refused_for_anon_and_signed_in_roles() {
    let Some(db) = empty_db().await else {
        return;
    };
    const ROLES: [&str; 3] = ["anon", "authenticated", "service_role"];
    for role in ROLES {
        // Roles are per server and other tests run in parallel: create once, keep. On a
        // reused server later runs migrate with these roles present; CI starts a fresh one.
        sqlx::query(AssertSqlSafe(format!(
            "do $$ begin create role {role} nologin;
             exception when duplicate_object or unique_violation then null; end $$"
        )))
        .execute(&db.pool)
        .await
        .unwrap();
    }
    migrate_up_to(&db.pool, 17).await;
    sqlx::query(
        "alter default privileges grant select on tables to anon, authenticated, service_role",
    )
    .execute(&db.pool)
    .await
    .unwrap();
    // The grant works on a new view, so the refusals below come from 0018.
    sqlx::query("create view public.probe as select 1 as one")
        .execute(&db.pool)
        .await
        .unwrap();
    MIGRATOR.run(&db.pool).await.unwrap();

    for role in ROLES {
        let (probe, summary): (bool, bool) = sqlx::query_as(
            "select has_table_privilege($1, 'public.probe', 'select'),
                    has_table_privilege($1, 'ops.usage_summary', 'select')",
        )
        .bind(role)
        .fetch_one(&db.pool)
        .await
        .unwrap();
        assert!(probe, "{role}: default privileges are in place");
        assert!(!summary, "{role} has no select on ops.usage_summary");

        let mut tx = db.pool.begin().await.unwrap();
        sqlx::query(AssertSqlSafe(format!("set local role {role}")))
            .execute(&mut *tx)
            .await
            .unwrap();
        let err = sqlx::query("select * from ops.usage_summary")
            .execute(&mut *tx)
            .await
            .unwrap_err()
            .into_database_error()
            .unwrap();
        assert_eq!(err.code().as_deref(), Some("42501"), "{role} is refused");
        tx.rollback().await.unwrap();
    }
    db.drop_db().await;
}

/// The public API has no route to the summary, with or without a login.
#[tokio::test]
async fn usage_summary_has_no_api_route() {
    let Some(db) = migrated_db().await else {
        return;
    };
    let app = app(&db.pool);
    let jwt = web_jwt("moth@test.local");
    for uri in [
        "/usage_summary",
        "/ops/usage_summary",
        "/v1/usage_summary",
        "/v1/ops/usage_summary",
    ] {
        for token in [None, Some(jwt.as_str())] {
            let (s, _) = call(&app, "GET", uri, token, None).await;
            assert_eq!(s, StatusCode::NOT_FOUND, "{uri}");
        }
    }
    db.drop_db().await;
}

#[tokio::test]
async fn ingest_stores_a_well_formed_cli_version_and_nulls_the_rest() {
    let Some((db, app, key, _)) = crud_fixture().await else {
        return;
    };
    for (sent, stored) in [
        (serde_json::json!("9.0.1"), Some("9.0.1")),
        (serde_json::Value::Null, None), // what CLIs up to 0.1.9 amount to
        (serde_json::json!("/Users/moth/x"), None),
        (serde_json::json!("9.0.1-beta"), None),
        (serde_json::json!("9.0.10000"), None),
        (serde_json::json!(9), None),
    ] {
        let sid = uuid::Uuid::new_v4().to_string();
        let body = serde_json::json!({
            "session_id": sid, "project_path": "r", "repo": "r", "cli_version": sent,
        });
        let (s, _) = call(&app, "POST", "/v1/telemetry", Some(&key), Some(body)).await;
        assert_eq!(s, StatusCode::ACCEPTED, "{sent}");
        let got: Option<String> =
            sqlx::query_scalar("select cli_version from token_logs where session_id = $1")
                .bind(&sid)
                .fetch_one(&db.pool)
                .await
                .unwrap();
        assert_eq!(got.as_deref(), stored, "{sent}");
    }
    db.drop_db().await;
}

// ---- #349: no stored column holds a path, whatever the client sends ---------

#[tokio::test]
async fn ingest_stores_no_absolute_path_in_any_column() {
    let Some((db, app, key, jwt)) = crud_fixture().await else {
        return;
    };
    for (path, name) in [
        ("/Users/moth/secret-client/app", "app"),
        ("/home/moth/secret-client/app/", "app"),
        ("C:\\Users\\moth\\secret-client\\app", "app"),
        ("~/secret-client/app", "app"),
        ("file:///Users/moth/secret-client/app", "app"),
        ("/Users/moth", "unknown"),
        ("/Users//moth", "unknown"),
        (" /Users/moth ", "unknown"),
        ("FILE:///Users/moth/secret-client/app", "app"),
        ("/Volumes/Old Disk/Users/moth", "unknown"),
        ("/x/~moth", "unknown"),
        ("/x/-mnt-c-Users-moth-secret-client-app", "unknown"),
        ("/x/-Users-moth-secret-client-app", "unknown"),
        ("C:\\x\\C--Users-moth-secret-client-app", "unknown"),
    ] {
        let sid = uuid::Uuid::new_v4().to_string();
        let mut body = serde_json::json!({
            "session_id": sid,
            "project_path": path,
            "repo": path,
            "model": path,
            "source": path,
            "cli_version": path,
            "mcp_servers": [path],
            "mcp_calls": { path: 1 },
            "model_usage": { path: [1, 2, 3, 4], name: [1, 1, 1, 1] },
            "hook_overhead_breakdown": { path: 5, name: 2, "text": path },
            "input_tokens": 2, "cache_read_input_tokens": 3,
            "cache_creation_input_tokens": 4, "output_tokens": 5,
            "counting_version": 2,
            "usage_buckets": [
                { "model": path, "subagent": true, "input": 1, "cache_read": 2,
                  "cache_write_5m": 3, "output": 4 },
                { "model": name, "input": 1, "cache_read": 1, "cache_write_1h": 1, "output": 1 },
            ],
        });
        // The second round updates a row that still holds the raw path, the
        // third has no repo and falls back to the project.
        for round in 0..3 {
            if round == 1 {
                sqlx::query("update token_logs set project_path = $1 where session_id = $2")
                    .bind(path)
                    .bind(&sid)
                    .execute(&db.pool)
                    .await
                    .unwrap();
            }
            if round == 2 {
                body.as_object_mut().unwrap().remove("repo");
            }
            let sent = Some(body.clone());
            let (s, _) = call(&app, "POST", "/v1/telemetry", Some(&key), sent).await;
            assert_eq!(s, StatusCode::ACCEPTED, "{path}");
            // The whole row, so a column added later is covered as well.
            let row: serde_json::Value =
                sqlx::query_scalar("select to_jsonb(t) from token_logs t where session_id = $1")
                    .bind(&sid)
                    .fetch_one(&db.pool)
                    .await
                    .unwrap();
            let text = row.to_string();
            for leak in ["/", "\\", "moth\"", "secret-client"] {
                assert!(!text.contains(leak), "{leak} in {text}");
            }
            assert_eq!(row["project_path"], name);
            assert_eq!(row["repo"], name);
            assert_eq!(
                row["model_usage"],
                serde_json::json!({ name: [2, 3, 4, 5] })
            );
            let buckets = row["usage_buckets"].as_array().unwrap();
            assert_eq!(buckets.len(), 2);
            for b in buckets {
                assert_eq!(b["model"], name);
            }
            assert_eq!(
                row["hook_overhead_breakdown"],
                serde_json::json!({ name: 7 })
            );
        }

        for id in [path, "-Users-moth-app"] {
            body["session_id"] = id.into();
            let sent = Some(body.clone());
            let (s, _) = call(&app, "POST", "/v1/telemetry", Some(&key), sent).await;
            assert_eq!(s, StatusCode::BAD_REQUEST, "{id}");
        }

        // The other endpoints that store a text the client sends.
        let label = Some(serde_json::json!({ "label": path }));
        let (s, created) = call(&app, "POST", "/v1/keys", Some(&jwt), label).await;
        assert_eq!(s, StatusCode::CREATED);
        assert_eq!(created["label"], name);
        let label: Option<String> =
            sqlx::query_scalar("select label from api_keys order by created_at desc limit 1")
                .fetch_one(&db.pool)
                .await
                .unwrap();
        assert_eq!(label.as_deref(), Some(name));
        for group in [
            serde_json::json!({ "group": path, "repos": ["tokenmoth"] }),
            serde_json::json!({ "group": "g", "repos": [path] }),
            serde_json::json!({ "group": "g", "repos": ["C--Users-moth-app"] }),
        ] {
            let (s, _) = call(&app, "POST", "/v1/repo-groups", Some(&key), Some(group)).await;
            assert_eq!(s, StatusCode::BAD_REQUEST, "{path}");
        }
    }
    let stored: i64 = sqlx::query_scalar("select count(*) from repo_aliases")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(stored, 0);
    db.drop_db().await;
}

// ---- #328: deleting an account also deletes its Supabase Auth user ----------

#[tokio::test]
async fn delete_me_removes_the_rows_then_the_auth_user() {
    use crate::tests::{mock_auth, MOCK_KEY};
    let Some(db) = migrated_db().await else {
        return;
    };
    auth_sessions_stub(&db.pool).await;
    let mock = mock_auth(200, serde_json::json!({})).await;
    let app = app_full(&db.pool, true, Some(&mock.url));
    let (sub, sid) = (uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
    add_session(&db.pool, sid, sub, None).await;
    let jwt = session_jwt(sub, Some(serde_json::json!(sid.to_string())));
    let (s, _) = call(&app, "GET", "/v1/me", Some(&jwt), None).await;
    assert_eq!(s, StatusCode::OK);
    let (s, _) = call(
        &app,
        "POST",
        "/v1/keys",
        Some(&jwt),
        Some(serde_json::json!({})),
    )
    .await;
    assert!(s.is_success(), "key created: {s}");
    let arg = sub.to_string();
    let before: i32 = ops_check(&db.pool, "user_rows", &arg).await.unwrap();
    assert!(before >= 2, "users row and api key, got {before}");
    assert!(mock.seen().is_empty(), "no admin call before the delete");

    let (s, _) = call(&app, "DELETE", "/v1/me", Some(&jwt), None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let after: i32 = ops_check(&db.pool, "user_rows", &arg).await.unwrap();
    assert_eq!(after, 0);
    let seen = mock.seen();
    assert_eq!(seen.len(), 1, "one admin call: {seen:?}");
    assert_eq!(seen[0].method, "DELETE");
    // The JWT's subject, never the local users.id.
    assert_eq!(seen[0].path, format!("/auth/v1/admin/users/{sub}"));
    assert_eq!(seen[0].apikey.as_deref(), Some(MOCK_KEY));
    db.drop_db().await;
}

#[tokio::test]
async fn delete_me_reports_a_failed_auth_delete_and_a_retry_finishes() {
    use crate::tests::{mock_auth, not_found};
    let Some(db) = migrated_db().await else {
        return;
    };
    let mock = mock_auth(500, serde_json::json!({"msg": "upstream detail"})).await;
    let app = app_full(&db.pool, false, Some(&mock.url));
    let sub = uuid::Uuid::new_v4();
    let jwt = session_jwt(sub, None);
    let (s, _) = call(&app, "GET", "/v1/me", Some(&jwt), None).await;
    assert_eq!(s, StatusCode::OK);

    let (s, body) = call(&app, "DELETE", "/v1/me", Some(&jwt), None).await;
    assert_eq!(s, StatusCode::BAD_GATEWAY);
    assert_eq!(
        body,
        serde_json::Value::Null,
        "plain text, no upstream detail"
    );
    // The rows went first; the sign-in stays, so the user can retry.
    let arg = sub.to_string();
    assert_eq!(
        ops_check::<i32>(&db.pool, "user_rows", &arg).await.unwrap(),
        0
    );

    // The retry signs in again (an empty users row), deletes it and finds the
    // Auth user gone or deletes it: both finish the job.
    for (status, body) in [(404, not_found()), (200, serde_json::json!({}))] {
        mock.answer(status, body);
        let (s, _) = call(&app, "DELETE", "/v1/me", Some(&jwt), None).await;
        assert_eq!(s, StatusCode::NO_CONTENT, "auth admin answered {status}");
        assert_eq!(
            ops_check::<i32>(&db.pool, "user_rows", &arg).await.unwrap(),
            0
        );
    }
    // The failed call tried three times (an outage is retried), the retries once.
    assert_eq!(mock.seen().len(), 5);
    db.drop_db().await;
}

#[tokio::test]
async fn delete_me_removes_a_row_recreated_while_it_ran() {
    use crate::tests::mock_auth;
    let Some(db) = migrated_db().await else {
        return;
    };
    let mock = mock_auth(200, serde_json::json!({})).await;
    let app = app_full(&db.pool, false, Some(&mock.url));
    let sub = uuid::Uuid::new_v4();
    let jwt = session_jwt(sub, None);
    let (s, _) = call(&app, "GET", "/v1/me", Some(&jwt), None).await;
    assert_eq!(s, StatusCode::OK);
    // Another tab's request lands between the row delete and the Auth call
    // and makes the users row again (get_or_create_user).
    mock.run_before_answer(
        &db.pool,
        &format!("insert into users (email, supabase_user_id) values ('tab@example.com', '{sub}')"),
    );
    let (s, _) = call(&app, "DELETE", "/v1/me", Some(&jwt), None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let n: i64 = sqlx::query_scalar("select count(*) from users")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(n, 0, "no row outlives the Auth user");
    db.drop_db().await;
}

#[tokio::test]
async fn delete_me_without_supabase_auth_calls_no_admin_api() {
    let Some(db) = migrated_db().await else {
        return;
    };
    // Self-hosted: no Supabase auth configured, so no auth_admin.
    let app = app(&db.pool);
    let jwt = session_jwt(uuid::Uuid::new_v4(), None);
    let (s, _) = call(&app, "GET", "/v1/me", Some(&jwt), None).await;
    assert_eq!(s, StatusCode::OK);
    let (s, _) = call(&app, "DELETE", "/v1/me", Some(&jwt), None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let n: i64 = sqlx::query_scalar("select count(*) from users")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(n, 0);
    db.drop_db().await;
}

// ---- #344: correct totals ---------------------------------------------------

/// `crud_fixture` without its sessions.
async fn empty_account() -> Option<(TestDb, Router, String, String)> {
    let fixture = crud_fixture().await?;
    sqlx::query("delete from token_logs")
        .execute(&fixture.0.pool)
        .await
        .unwrap();
    Some(fixture)
}

/// What the CLI sends for a made-up session with two subagents (the numbers of
/// `crates/cli/fixtures`, times 100).
fn corrected_body(session: &str) -> serde_json::Value {
    serde_json::json!({
        "session_id": session, "project_path": "demo-app", "repo": "demo-app",
        "model": "claude-opus-5-5",
        "input_tokens": 11_700, "cache_read_input_tokens": 13_000_000,
        "cache_creation_input_tokens": 2_600_000, "output_tokens": 105_000,
        "model_usage": {
            "claude-opus-5-5": [1_500, 2_000_000, 2_100_000, 70_000],
            "claude-sonnet-5-5": [10_000, 0, 500_000, 30_000],
            "claude-haiku-5-5": [200, 11_000_000, 0, 5_000],
        },
        "counting_version": 2,
        "usage_buckets": [
            { "model": "claude-opus-5-5", "subagent": false, "fast": false, "over_100k": false,
              "input": 1_500, "cache_read": 2_000_000, "cache_write_5m": 100_000,
              "cache_write_1h": 2_000_000, "output": 70_000 },
            { "model": "claude-sonnet-5-5", "subagent": true, "fast": false, "over_100k": false,
              "input": 10_000, "cache_read": 0, "cache_write_5m": 500_000,
              "cache_write_1h": 0, "output": 30_000 },
            { "model": "claude-haiku-5-5", "subagent": true, "fast": false, "over_100k": true,
              "input": 200, "cache_read": 11_000_000, "cache_write_5m": 0,
              "cache_write_1h": 0, "output": 5_000 },
        ],
    })
}

/// The same session as CLI 0.1.9 reports it: lines repeated, no subagents.
fn old_body(session: &str) -> serde_json::Value {
    serde_json::json!({
        "session_id": session, "project_path": "demo-app", "repo": "demo-app",
        "model": "claude-opus-5-5",
        "input_tokens": 1_000_000, "cache_read_input_tokens": 4_000_000,
        "cache_creation_input_tokens": 1_000_000, "output_tokens": 100_000,
        "model_usage": { "claude-opus-5-5": [1_000_000, 4_000_000, 1_000_000, 100_000] },
    })
}

#[tokio::test]
async fn migration_0019_marks_existing_rows_as_old_counting() {
    let Some(db) = empty_db().await else {
        return;
    };
    migrate_up_to(&db.pool, 18).await;
    let user = insert_user(&db.pool, "old@test.local").await;
    insert_session(&db.pool, user, "demo-app", 5).await;
    MIGRATOR.run(&db.pool).await.unwrap();
    let (version, buckets): (i16, serde_json::Value) =
        sqlx::query_as("select counting_version, usage_buckets from token_logs")
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!((version, buckets), (1, serde_json::json!([])));
    db.drop_db().await;
}

/// A backfill saves its cutoff only when this header says the rows were kept as
/// corrected ones; the CLI reads a missing one as an API from before #344.
#[tokio::test]
async fn ingest_names_the_counting_version_it_stores() {
    use tower::ServiceExt;
    let Some((db, app, key, _)) = empty_account().await else {
        return;
    };
    let req = axum::http::Request::builder()
        .method("POST")
        .uri("/v1/telemetry")
        .header("authorization", format!("Bearer {key}"))
        .header("content-type", "application/json")
        .body(axum::body::Body::from(corrected_body("s1").to_string()))
        .unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::ACCEPTED);
    assert_eq!(
        res.headers()["x-tokenmoth-counting-version"],
        crate::usage::CORRECT_COUNTING.to_string()
    );
    db.drop_db().await;
}

#[tokio::test]
async fn costs_follow_model_version_and_agree_in_every_view() {
    let Some((db, app, key, jwt)) = empty_account().await else {
        return;
    };
    let (s, _) = call(
        &app,
        "POST",
        "/v1/telemetry",
        Some(&key),
        Some(corrected_body("s1")),
    )
    .await;
    assert_eq!(s, StatusCode::ACCEPTED);

    let (_, d) = call(&app, "GET", "/v1/dashboard?since=24h", Some(&jwt), None).await;
    assert_eq!(d["api_cost_usd"], 20.44);
    assert_eq!(d["subagent_cost_usd"], 2.13);
    assert_eq!(d["subagent_tokens"], 545_200);
    assert_eq!(d["old_estimate_sessions"], 0);
    assert_eq!(d["prices_as_of"], pricing::PRICES_AS_OF);
    assert_eq!(d["repos"][0]["estimated_cost_usd"], 20.44);
    assert_eq!(d["repos"][0]["subagent_tokens"], 545_200);
    assert_eq!(d["series"][0]["estimated_cost_usd"], 20.44);
    assert_eq!(d["models"][0]["model"], "claude-opus-5-5");
    assert_eq!(d["models"][0]["estimated_cost_usd"], 18.31);
    assert_eq!(d["models"][0]["price_listed"], true);

    let (_, v) = call(&app, "GET", "/v1/repos?since=24h", Some(&jwt), None).await;
    assert_eq!(v["repos"][0]["estimated_cost_usd"], 20.44);
    for uri in [
        "/v1/repos/demo-app/series?since=24h",
        "/v1/series?since=24h",
    ] {
        let (_, v) = call(&app, "GET", uri, Some(&jwt), None).await;
        assert_eq!(v["points"][0]["estimated_cost_usd"], 20.44, "{uri}");
    }
    let (_, v) = call(&app, "GET", "/v1/models?since=24h", Some(&jwt), None).await;
    assert_eq!(v[0]["estimated_cost_usd"], 18.31);
    let (_, v) = call(&app, "GET", "/v1/budget", Some(&jwt), None).await;
    assert_eq!(v["spend_usd"], 20.44);

    for uri in ["/v1/sessions?since=24h", "/v1/session/s1"] {
        let (_, v) = call(&app, "GET", uri, Some(&jwt), None).await;
        let row = if v.is_array() { &v[0] } else { &v };
        assert_eq!(row["subagent_tokens"], 545_200, "{uri}");
        assert_eq!(row["old_estimate"], false, "{uri}");
    }
    let (_, v) = call(&app, "GET", "/v1/session/s1", Some(&jwt), None).await;
    assert_eq!(
        v["subagent_usage"],
        serde_json::json!([10_200, 11_000_000, 500_000, 35_000])
    );
    db.drop_db().await;
}

#[tokio::test]
async fn importing_again_replaces_an_old_estimate_and_never_adds() {
    let Some((db, app, key, jwt)) = empty_account().await else {
        return;
    };
    let dashboard = || call(&app, "GET", "/v1/dashboard?since=24h", Some(&jwt), None);

    // An older CLI still works; its session is marked.
    let (s, _) = call(
        &app,
        "POST",
        "/v1/telemetry",
        Some(&key),
        Some(old_body("s1")),
    )
    .await;
    assert_eq!(s, StatusCode::ACCEPTED);
    let (_, d) = dashboard().await;
    assert_eq!(d["old_estimate_sessions"], 1);
    assert_eq!(d["subagent_tokens"], 0);
    // 1M in, 4M cache read, 1M cache write, 100k out at Opus 5.5 prices.
    assert_eq!(d["api_cost_usd"], 11.8);
    let (_, v) = call(&app, "GET", "/v1/session/s1", Some(&jwt), None).await;
    assert_eq!(v["old_estimate"], true);

    // Importing the corrected session twice, then an old CLI reporting it once
    // more, all leave exactly the corrected numbers.
    for body in [corrected_body("s1"), corrected_body("s1"), old_body("s1")] {
        let (s, _) = call(&app, "POST", "/v1/telemetry", Some(&key), Some(body)).await;
        assert_eq!(s, StatusCode::ACCEPTED);
        let (_, d) = dashboard().await;
        assert_eq!(d["old_estimate_sessions"], 0);
        assert_eq!(d["api_cost_usd"], 20.44);
        assert_eq!(d["trends"]["current_tokens"], 2_716_700);
        assert_eq!(d["repos"][0]["sessions"], 1);
    }
    db.drop_db().await;
}

#[tokio::test]
async fn rows_without_a_model_split_and_desktop_rows_are_priced_too() {
    let Some((db, app, key, jwt)) = empty_account().await else {
        return;
    };
    let body = serde_json::json!({
        "session_id": "d1", "project_path": "desktop", "repo": "desktop",
        "model": "claude-sonnet-9", "input_tokens": 1_000_000, "source": "desktop_mcp",
    });
    let (s, _) = call(&app, "POST", "/v1/telemetry", Some(&key), Some(body)).await;
    assert_eq!(s, StatusCode::ACCEPTED);
    let (_, d) = call(&app, "GET", "/v1/dashboard?since=24h", Some(&jwt), None).await;
    assert_eq!(
        d["api_cost_usd"], 2.0,
        "unknown Sonnet: newest listed Sonnet"
    );
    assert_eq!(d["models"][0]["price_listed"], false);
    assert_eq!(
        d["old_estimate_sessions"], 0,
        "a desktop session cannot be imported again"
    );
    db.drop_db().await;
}

#[tokio::test]
async fn buckets_that_contradict_the_totals_are_rejected() {
    let Some((db, app, key, _)) = empty_account().await else {
        return;
    };
    let mut wrong_sum = corrected_body("s1");
    wrong_sum["output_tokens"] = 1.into();
    let mut missing = corrected_body("s1");
    missing["usage_buckets"] = serde_json::json!([]);
    let mut negative = corrected_body("s1");
    negative["usage_buckets"][0]["input"] = (-1).into();
    let mut version = corrected_body("s1");
    version["counting_version"] = 0.into();
    for body in [wrong_sum, missing, negative, version] {
        let (s, _) = call(&app, "POST", "/v1/telemetry", Some(&key), Some(body)).await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
    }
    db.drop_db().await;
}

// ---- #352: migration 0020 reduces the paths in rows stored before #351 ------

const MIGRATION_0020: &str = include_str!("../../../migrations/0020_reduce_stored_paths.sql");

/// Every table the migration writes to, as text, in a fixed order.
async fn stored_rows(pool: &PgPool) -> Vec<String> {
    sqlx::query_scalar(
        "select r from (
           select to_jsonb(t)::text as r from token_logs t
           union all select to_jsonb(a)::text from repo_aliases a
           union all select to_jsonb(k)::text from api_keys k) x
         order by r collate \"C\"",
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

/// A row as an API before #351 stored it: every text exactly as it was sent.
async fn insert_raw_row(pool: &PgPool, user: uuid::Uuid, session: &str, repo: &str, raw: &str) {
    let name = clean_name(raw);
    sqlx::query(
        "insert into token_logs (user_id, session_id, repo, project_path, model, source,
                                 mcp_servers, mcp_calls, model_usage, hook_overhead_breakdown,
                                 input_tokens, turn_count)
         values ($1, $2, $3, $4, $4, $4, $5, $6, $7, $8, 9, 1)",
    )
    .bind(user)
    .bind(session)
    .bind(repo)
    .bind(raw)
    .bind(serde_json::json!([raw, "other"]))
    .bind(serde_json::json!({ raw: 1, "other": 4 }))
    .bind(serde_json::json!({ raw: [1, 2, 3, 4], "other": [5, 6, 7, 8] }))
    .bind(serde_json::json!({ raw: 5, "other": 1, "text": raw, "half": 0.5 }))
    .execute(pool)
    .await
    .unwrap();
    if name != raw {
        // The reduced name is there already, so its counts have to be merged.
        sqlx::query(
            "update token_logs set
               mcp_calls = mcp_calls || jsonb_build_object($2::text, 2),
               model_usage = model_usage || jsonb_build_object($2::text, '[10, 20, 30, 40]'::jsonb),
               hook_overhead_breakdown = hook_overhead_breakdown || jsonb_build_object($2::text, 7)
             where session_id = $1",
        )
        .bind(session)
        .bind(&name)
        .execute(pool)
        .await
        .unwrap();
    }
}

#[tokio::test]
async fn migration_0020_reduces_stored_rows_like_ingest_and_runs_twice() {
    let Some(db) = empty_db().await else { return };
    migrate_up_to(&db.pool, 19).await;
    let user = insert_user(&db.pool, "paths@test.local").await;

    // Compared with the Rust functions below, so the two cannot drift apart.
    let values = [
        "/Users/moth/secret-client/app",
        "/home/moth/secret-client/app/",
        "C:\\Users\\moth\\secret-client\\app",
        "D:\\",
        "D:",
        "/",
        "~/secret-client/app",
        "file:///Users/moth/secret-client/app",
        "/Users/moth",
        "/Users//moth",
        " /Users/moth ",
        "\u{a0}/Users/moth\u{2003}",
        "C:\\Users\\moth",
        "/mnt/c/Users/moth",
        "\\\\wsl$\\Ubuntu\\home\\moth",
        "/Volumes/Old Disk/Users/moth",
        "/srv/home/app",
        "/x/~moth",
        "~moth",
        "-Users-moth-secret-client-app",
        "/x/-mnt-c-Users-moth-secret-client-app",
        "C--Users-moth-secret-client-app",
        "\u{e9}--users-app",
        "-dashed",
        "anthropic/claude-x",
        "claude-opus-5-5",
        "SessionStart:startup",
        "with space",
        "m\u{f6}tte",
        "100%_\"quoted\"",
        "..",
        "unknown",
        "",
    ];
    for (i, raw) in values.iter().enumerate() {
        insert_raw_row(&db.pool, user, &format!("s{i}"), "app", raw).await;
    }
    // A path as session id, twice with the same last segment.
    for (i, id) in ["/Users/moth/a/log", "/Users/moth/b/log", "-Users-moth-log"]
        .iter()
        .enumerate()
    {
        insert_raw_row(&db.pool, user, id, &format!("by-id-{i}"), "plain").await;
    }
    // Run from the home directory: the repo name is the username.
    insert_raw_row(&db.pool, user, "home", "moth", "/Users/moth").await;
    // What a client that sent no breakdown left behind, and a count at the limit.
    insert_raw_row(&db.pool, user, "null", "app", "plain").await;
    sqlx::query(
        "update token_logs set hook_overhead_breakdown = 'null', mcp_servers = 'null',
                model_usage = '{\"m\": [1, null, 2.5, 4], \"n\": 5}',
                mcp_calls = '{\"/a/x\": 9223372036854775807, \"x\": 1}' where session_id = 'null'",
    )
    .execute(&db.pool)
    .await
    .unwrap();

    for (repo, group) in [
        ("kept", "group"),
        ("client/app", "group"),
        ("~moth", "group"),
        ("one", "/Users/moth/secret-client/team"),
        ("two", "/Users/moth"),
        ("three", "work / laptop"),
        // Two groups that would become one.
        ("four", "/Users/moth/a/same"),
        ("five", "/Users/moth/b/same"),
        // The new name is a repo with sessions, a member of another group, its own member.
        ("six", "/Users/moth/a/app"),
        ("seven", "/Users/moth/a/kept"),
        ("eight", "/Users/moth/a/eight"),
        // The username, from the session that ran in the home directory.
        ("moth", "private"),
    ] {
        alias(&db.pool, user, repo, group).await;
    }
    for (i, raw) in values.iter().chain(&["work / laptop"]).enumerate() {
        sqlx::query("insert into api_keys (key_hash, key_prefix, user_id, label) values ($1, 'tm_', $2, $3)")
            .bind(format!("h{i}"))
            .bind(user)
            .bind(raw)
            .execute(&db.pool)
            .await
            .unwrap();
    }
    sqlx::query("insert into api_keys (key_hash, key_prefix, user_id) values ('none', 'tm_', $1)")
        .bind(user)
        .execute(&db.pool)
        .await
        .unwrap();
    let count = "select count(*) from token_logs";
    let before: i64 = sqlx::query_scalar(count).fetch_one(&db.pool).await.unwrap();

    MIGRATOR.run(&db.pool).await.expect("0020 applies");

    for (i, raw) in values.iter().enumerate() {
        let row: serde_json::Value =
            sqlx::query_scalar("select to_jsonb(t) from token_logs t where session_id = $1")
                .bind(format!("s{i}"))
                .fetch_one(&db.pool)
                .await
                .unwrap();
        let name = clean_name(raw);
        let merged = name != *raw;
        assert_eq!(row["repo"], "app", "{raw:?}");
        assert_eq!(row["project_path"], clean_repo(raw), "{raw:?}");
        assert_eq!(row["model"], name, "{raw:?}");
        assert_eq!(row["source"], name, "{raw:?}");
        assert_eq!(row["mcp_servers"], serde_json::json!([name, "other"]));
        assert_eq!(
            row["mcp_calls"],
            serde_json::json!({ name.as_str(): if merged { 3 } else { 1 }, "other": 4 }),
            "{raw:?}"
        );
        let usage = if merged {
            [11, 22, 33, 44]
        } else {
            [1, 2, 3, 4]
        };
        assert_eq!(
            row["model_usage"],
            serde_json::json!({ name.as_str(): usage, "other": [5, 6, 7, 8] }),
            "{raw:?}"
        );
        assert_eq!(
            row["hook_overhead_breakdown"],
            serde_json::json!({ name.as_str(): if merged { 12 } else { 5 }, "other": 1 }),
            "{raw:?}"
        );
        assert_eq!(row["input_tokens"], 9);

        let label: String = sqlx::query_scalar("select label from api_keys where key_hash = $1")
            .bind(format!("h{i}"))
            .fetch_one(&db.pool)
            .await
            .unwrap();
        let typed = if is_absolute_path(raw) {
            clean_repo(raw)
        } else {
            raw.to_string()
        };
        assert_eq!(label, typed, "{raw:?}");
    }

    let ids: Vec<String> =
        sqlx::query_scalar("select session_id from token_logs where repo like 'by-id-%'")
            .fetch_all(&db.pool)
            .await
            .unwrap();
    assert_eq!(ids.len(), 3);
    assert!(
        ids.iter().all(|id| uuid::Uuid::parse_str(id).is_ok()),
        "{ids:?}"
    );
    let home: String = sqlx::query_scalar("select repo from token_logs where session_id = 'home'")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(home, "unknown");
    let odd: serde_json::Value =
        sqlx::query_scalar("select to_jsonb(t) from token_logs t where session_id = 'null'")
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(odd["hook_overhead_breakdown"], serde_json::json!({}));
    assert_eq!(odd["mcp_calls"], serde_json::json!({ "x": i64::MAX }));
    assert_eq!(odd["mcp_servers"], serde_json::json!([]));
    assert_eq!(odd["model_usage"], serde_json::json!({ "m": [1, 0, 0, 4] }));

    let groups: Vec<(String, String)> =
        sqlx::query_as("select repo, group_name from repo_aliases order by repo")
            .fetch_all(&db.pool)
            .await
            .unwrap();
    let groups: Vec<(&str, &str)> = groups.iter().map(|g| (&*g.0, &*g.1)).collect();
    assert_eq!(
        groups,
        [
            ("kept", "group"),
            ("one", "team"),
            ("three", "work / laptop")
        ]
    );

    let first = stored_rows(&db.pool).await;
    let after: i64 = sqlx::query_scalar(count).fetch_one(&db.pool).await.unwrap();
    assert_eq!(after, before, "no session is lost");
    for leak in ["moth", "secret-client"] {
        assert!(!first.iter().any(|r| r.contains(leak)), "{leak} is left");
    }

    // The second run changes nothing, not even by rewriting a row with equal values.
    let xmin = "select array_agg(x order by x) from (
                  select id::text || ':' || xmin::text as x from token_logs
                  union all select repo || ':' || xmin::text from repo_aliases
                  union all select key_hash || ':' || xmin::text from api_keys) v";
    let versions: Vec<String> = sqlx::query_scalar(xmin).fetch_one(&db.pool).await.unwrap();
    sqlx::raw_sql(MIGRATION_0020)
        .execute(&db.pool)
        .await
        .unwrap();
    assert_eq!(stored_rows(&db.pool).await, first);
    let again: Vec<String> = sqlx::query_scalar(xmin).fetch_one(&db.pool).await.unwrap();
    assert_eq!(again, versions);

    db.drop_db().await;
}

/// A report that is being stored while the migration starts must win: the
/// migration waits for it instead of writing back what it read before.
#[tokio::test]
async fn migration_0020_keeps_a_report_that_arrives_while_it_starts() {
    let Some(db) = empty_db().await else { return };
    migrate_up_to(&db.pool, 19).await;
    let user = insert_user(&db.pool, "race@test.local").await;
    insert_raw_row(&db.pool, user, "s", "app", "/Users/moth/app").await;

    let mut report = db.pool.begin().await.unwrap();
    sqlx::query(
        "update token_logs set input_tokens = 500, model = 'm2', project_path = 'app',
                model_usage = '{\"m2\": [500, 0, 0, 0]}' where session_id = 's'",
    )
    .execute(&mut *report)
    .await
    .unwrap();
    let pool = db.pool.clone();
    let migration = tokio::spawn(async move { MIGRATOR.run(&pool).await });
    let mut waits = false;
    for _ in 0..200 {
        waits = sqlx::query_scalar(
            "select exists (select 1 from pg_stat_activity
              where datname = current_database() and wait_event_type = 'Lock')",
        )
        .fetch_one(&db.pool)
        .await
        .unwrap();
        if waits {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert!(waits, "the migration waits for the open report");
    report.commit().await.unwrap();
    migration.await.unwrap().expect("0020 applies");

    let row: (i64, String, serde_json::Value) =
        sqlx::query_as("select input_tokens, model, model_usage from token_logs")
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(
        row,
        (
            500,
            "m2".into(),
            serde_json::json!({ "m2": [500, 0, 0, 0] })
        )
    );
    db.drop_db().await;
}
