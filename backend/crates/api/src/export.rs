//! `GET /v1/export`: the user's data as a download (#29, #372).
//!
//! `format=json` is one file with every field the app's tables hold about the user
//! (#383); it ignores `data`. `since` limits its sessions and limit readings only.
//! The few columns left out are in `tests::LEFT_OUT`, each with the reason, and a
//! new column fails a test until it is listed. Supabase's own `auth` schema (the
//! sign-in: linked Google or GitHub identity, sign-in sessions) is left out: Supabase
//! manages it, its layout can change without a migration here, and it does not exist
//! on a self-hosted server. The settings page says so and offers it by email.
//!
//! A CSV file holds one table, picked with `data`: `sessions` (default), `models`
//! (one line per session, model and price condition) or `limits`.

use crate::{auth_supabase_user, internal, mask_key, parse_since, usage, AppState};
use axum::{
    extract::{Query, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{types::Json as Jsonb, PgExecutor};
use std::collections::HashMap;

#[derive(Deserialize)]
pub struct ExportQuery {
    since: Option<String>,
    format: Option<String>,
    data: Option<String>,
}

#[derive(Serialize)]
struct Session {
    session_id: String,
    repo: String,
    model: String,
    input_tokens: i64,
    output_tokens: i64,
    cache_read_input_tokens: i64,
    cache_creation_input_tokens: i64,
    ended_at: DateTime<Utc>,
    /// Counted by a CLI before #344: some usage more than once, subagents not at all.
    old_estimate: bool,
    /// "claude_code_hook", or "desktop_mcp": counts the model reported itself.
    source: String,
    /// Adds up to the token counts above.
    usage: Vec<usage::ExportLine>,
}

#[derive(sqlx::FromRow, Serialize)]
struct LimitReading {
    read_at: DateTime<Utc>,
    limit_window: String,
    used_pct: f64,
    resets_at: DateTime<Utc>,
    session_id: String,
    repo: String,
}

/// The stored fields of a session that only the JSON file has.
#[derive(sqlx::FromRow, Serialize)]
struct SessionDetails {
    #[serde(skip)]
    session_id: String,
    project_path: String,
    /// When the server first received the session.
    created_at: DateTime<Utc>,
    cli_version: Option<String>,
    counting_version: i16,
    hook_overhead_tokens: i64,
    hook_overhead_breakdown: Jsonb<serde_json::Value>,
    mcp_servers: Jsonb<serde_json::Value>,
    mcp_calls: Jsonb<serde_json::Value>,
    baseline_tokens: i64,
    turn_count: i64,
    /// One entry per turn, in `TOKEN_ORDER`. Typed: a JSON value per number would
    /// take many times the memory.
    turn_usage: Jsonb<Vec<[i64; 4]>>,
    /// Per model, in `TOKEN_ORDER`.
    model_usage: Jsonb<serde_json::Value>,
}

#[derive(Serialize)]
struct FullSession {
    #[serde(flatten)]
    session: Session,
    #[serde(flatten)]
    details: Option<SessionDetails>,
}

#[derive(sqlx::FromRow, Serialize)]
struct Account {
    id: uuid::Uuid,
    supabase_user_id: Option<uuid::Uuid>,
    email: String,
    created_at: DateTime<Utc>,
    /// 0 = no budget.
    budget_usd: f64,
    limits_on: bool,
    plan: String,
    stripe_customer_id: Option<String>,
    stripe_subscription_id: Option<String>,
    subscription_status: Option<String>,
}

#[derive(sqlx::FromRow, Serialize)]
struct ApiKey {
    id: uuid::Uuid,
    label: Option<String>,
    /// As on the settings page. The key itself is not stored, its hash is left out.
    #[sqlx(rename = "key_prefix")]
    masked: String,
    created_at: DateTime<Utc>,
    revoked_at: Option<DateTime<Utc>>,
}

#[derive(sqlx::FromRow, Serialize)]
struct RepoGroupMember {
    repo: String,
    group_name: String,
    created_at: DateTime<Utc>,
}

/// What the four numbers in `turn_usage` and `model_usage` are.
const TOKEN_ORDER: [&str; 4] = [
    "input_tokens",
    "cache_read_input_tokens",
    "cache_creation_input_tokens",
    "output_tokens",
];

#[derive(Serialize)]
struct ExportFile {
    account: Account,
    api_keys: Vec<ApiKey>,
    repo_groups: Vec<RepoGroupMember>,
    token_order: [&'static str; 4],
    sessions: Vec<FullSession>,
    limit_readings: Vec<LimitReading>,
}

/// Make one text value safe for a CSV cell: RFC-4180 quoting (wrap when the
/// value contains comma/quote/CR/LF, double inner quotes) plus a leading `'`
/// for values starting with `=`, `+`, `-` or `@` so spreadsheet apps never
/// interpret user-controlled data as a formula (CSV injection).
fn csv_field(s: &str) -> String {
    let mut v = String::with_capacity(s.len() + 2);
    if matches!(s.chars().next(), Some('=' | '+' | '-' | '@')) {
        v.push('\'');
    }
    v.push_str(s);
    if v.contains(',') || v.contains('"') || v.contains('\n') || v.contains('\r') {
        format!("\"{}\"", v.replace('"', "\"\""))
    } else {
        v
    }
}

async fn sessions(
    db: impl PgExecutor<'_>,
    user_id: uuid::Uuid,
    cutoff: Option<DateTime<Utc>>,
) -> Result<Vec<Session>, sqlx::Error> {
    let rows = usage::export_rows(db, user_id, cutoff).await?;
    let mut out: Vec<Session> = Vec::new();
    // The lines of one session follow each other.
    for r in rows {
        if out.last().map(|s| &s.session_id) != Some(&r.session_id) {
            out.push(Session {
                old_estimate: usage::is_old_estimate(r.counting_version, &r.source),
                session_id: r.session_id,
                repo: r.repo,
                model: r.session_model,
                input_tokens: r.session_input,
                output_tokens: r.session_output,
                cache_read_input_tokens: r.session_cache_read,
                cache_creation_input_tokens: r.session_cache_creation,
                ended_at: r.ended_at,
                source: r.source,
                usage: Vec::new(),
            });
        }
        if let Some(s) = out.last_mut() {
            s.usage.push(r.line);
        }
    }
    Ok(out)
}

async fn limit_readings(
    db: impl PgExecutor<'_>,
    user_id: uuid::Uuid,
    cutoff: Option<DateTime<Utc>>,
) -> Result<Vec<LimitReading>, sqlx::Error> {
    sqlx::query_as(
        "select created_at as read_at, limit_window, used_pct, resets_at, session_id, repo
         from limit_readings
         where user_id = $1 and ($2::timestamptz is null or created_at >= $2)
         order by id desc",
    )
    .bind(user_id)
    .bind(cutoff)
    .fetch_all(db)
    .await
}

/// The whole JSON file, read from one snapshot: a report that arrives meanwhile
/// cannot make its parts disagree.
async fn export_file(
    db: &sqlx::PgPool,
    user_id: uuid::Uuid,
    cutoff: Option<DateTime<Utc>>,
) -> Result<ExportFile, sqlx::Error> {
    let mut tx = db
        .begin_with("begin isolation level repeatable read read only")
        .await?;
    let account = sqlx::query_as(
        "select id, supabase_user_id, email, created_at, budget_usd, limits_on, plan,
                stripe_customer_id, stripe_subscription_id, subscription_status
         from users where id = $1",
    )
    .bind(user_id)
    .fetch_one(&mut *tx)
    .await?;
    let mut api_keys: Vec<ApiKey> = sqlx::query_as(
        "select id, label, key_prefix, created_at, revoked_at from api_keys
         where user_id = $1 order by created_at desc",
    )
    .bind(user_id)
    .fetch_all(&mut *tx)
    .await?;
    for k in &mut api_keys {
        k.masked = mask_key(&k.masked);
    }
    let repo_groups = sqlx::query_as(
        "select repo, group_name, created_at from repo_aliases
         where user_id = $1 order by group_name, repo",
    )
    .bind(user_id)
    .fetch_all(&mut *tx)
    .await?;
    let details: Vec<SessionDetails> = sqlx::query_as(
        "select session_id, project_path, created_at, cli_version, counting_version,
                hook_overhead_tokens, hook_overhead_breakdown, mcp_servers, mcp_calls,
                baseline_tokens, turn_count, turn_usage, model_usage
         from token_logs
         where user_id = $1 and ($2::timestamptz is null or ended_at >= $2)",
    )
    .bind(user_id)
    .bind(cutoff)
    .fetch_all(&mut *tx)
    .await?;
    let mut details: HashMap<String, SessionDetails> = details
        .into_iter()
        .map(|d| (d.session_id.clone(), d))
        .collect();
    let sessions = sessions(&mut *tx, user_id, cutoff)
        .await?
        .into_iter()
        .map(|session| FullSession {
            details: details.remove(&session.session_id),
            session,
        })
        .collect();
    let limit_readings = limit_readings(&mut *tx, user_id, cutoff).await?;
    tx.commit().await?;
    Ok(ExportFile {
        account,
        api_keys,
        repo_groups,
        token_order: TOKEN_ORDER,
        sessions,
        limit_readings,
    })
}

// New columns go at the end: spreadsheets and scripts may read by position.
fn sessions_csv(sessions: &[Session]) -> String {
    let mut csv = String::from(
        "session_id,repo,model,input_tokens,output_tokens,cache_read_tokens,cache_creation_tokens,ended_at,old_estimate,source\n",
    );
    for s in sessions {
        csv.push_str(&format!(
            "{},{},{},{},{},{},{},{},{},{}\n",
            csv_field(&s.session_id),
            csv_field(&s.repo),
            csv_field(&s.model),
            s.input_tokens,
            s.output_tokens,
            s.cache_read_input_tokens,
            s.cache_creation_input_tokens,
            s.ended_at.to_rfc3339(),
            s.old_estimate,
            csv_field(&s.source)
        ));
    }
    csv
}

fn models_csv(sessions: &[Session]) -> String {
    let mut csv = String::from(
        "session_id,repo,ended_at,model,subagent,fast,over_100k,input_tokens,output_tokens,cache_read_tokens,cache_creation_5m_tokens,cache_creation_1h_tokens,old_estimate,source\n",
    );
    for s in sessions {
        for l in &s.usage {
            csv.push_str(&format!(
                "{},{},{},{},{},{},{},{},{},{},{},{},{},{}\n",
                csv_field(&s.session_id),
                csv_field(&s.repo),
                s.ended_at.to_rfc3339(),
                csv_field(&l.model),
                l.subagent,
                l.fast,
                l.over_100k,
                l.input_tokens,
                l.output_tokens,
                l.cache_read_input_tokens,
                l.cache_creation_5m_input_tokens,
                l.cache_creation_1h_input_tokens,
                s.old_estimate,
                csv_field(&s.source)
            ));
        }
    }
    csv
}

fn limits_csv(readings: &[LimitReading]) -> String {
    let mut csv = String::from("read_at,limit_window,used_pct,resets_at,session_id,repo\n");
    for r in readings {
        csv.push_str(&format!(
            "{},{},{},{},{},{}\n",
            r.read_at.to_rfc3339(),
            r.limit_window,
            r.used_pct,
            r.resets_at.to_rfc3339(),
            csv_field(&r.session_id),
            csv_field(&r.repo)
        ));
    }
    csv
}

pub async fn export(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<ExportQuery>,
) -> Result<Response, (StatusCode, String)> {
    let (user_id, _) = auth_supabase_user(&st, &headers).await?;
    let since = q.since.unwrap_or_else(|| "30d".to_string());
    let cutoff =
        parse_since(&since).ok_or((StatusCode::BAD_REQUEST, "invalid `since`".to_string()))?;

    if q.format.as_deref() == Some("json") {
        let file = export_file(&st.db, user_id, cutoff)
            .await
            .map_err(internal)?;
        let name = "attachment; filename=\"tokenmoth-export.json\"";
        return Ok(([(header::CONTENT_DISPOSITION, name)], Json(file)).into_response());
    }

    let (name, csv) = match q.data.as_deref().unwrap_or("sessions") {
        "sessions" => (
            "attachment; filename=\"tokenmoth-export.csv\"",
            sessions_csv(&sessions(&st.db, user_id, cutoff).await.map_err(internal)?),
        ),
        "models" => (
            "attachment; filename=\"tokenmoth-export-models.csv\"",
            models_csv(&sessions(&st.db, user_id, cutoff).await.map_err(internal)?),
        ),
        "limits" => (
            "attachment; filename=\"tokenmoth-export-limits.csv\"",
            limits_csv(
                &limit_readings(&st.db, user_id, cutoff)
                    .await
                    .map_err(internal)?,
            ),
        ),
        _ => return Err((StatusCode::BAD_REQUEST, "invalid `data`".to_string())),
    };
    Ok((
        [
            (header::CONTENT_TYPE, "text/csv; charset=utf-8"),
            (header::CONTENT_DISPOSITION, name),
        ],
        csv,
    )
        .into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db_tests::{app, call, insert_user, migrated_db, web_jwt};
    use axum::Router;
    use serde_json::json;

    #[test]
    fn csv_field_quotes_and_neutralizes_formulas() {
        // Plain values pass through.
        assert_eq!(csv_field("my-repo"), "my-repo"); // leading '-' only triggers at start
        assert_eq!(csv_field("plain"), "plain");
        // RFC-4180: comma/quote/newline force quoting; inner quotes doubled.
        assert_eq!(csv_field("a,b"), "\"a,b\"");
        assert_eq!(csv_field("he said \"hi\""), "\"he said \"\"hi\"\"\"");
        assert_eq!(csv_field("line1\nline2"), "\"line1\nline2\"");
        // Formula injection: leading = + - @ gets a neutralizing apostrophe.
        assert_eq!(csv_field("=cmd()"), "'=cmd()");
        assert_eq!(csv_field("+1"), "'+1");
        assert_eq!(csv_field("-2"), "'-2");
        assert_eq!(csv_field("@x"), "'@x");
        // Both at once: prefix then quote.
        assert_eq!(csv_field("=1,2"), "\"'=1,2\"");
        assert_eq!(csv_field(""), "");
    }

    async fn csv(app: &Router, jwt: &str, query: &str) -> String {
        use tower::ServiceExt;
        let req = axum::http::Request::builder()
            .uri(format!("/v1/export?format=csv&{query}"))
            .header("authorization", format!("Bearer {jwt}"))
            .body(axum::body::Body::empty())
            .unwrap();
        let res = app.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK, "{query}");
        assert_eq!(res.headers()["content-type"], "text/csv; charset=utf-8");
        let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
            .await
            .unwrap();
        String::from_utf8(bytes.to_vec()).unwrap()
    }

    #[tokio::test]
    async fn export_has_the_split_the_old_mark_and_the_limit_readings() {
        let Some(db) = migrated_db().await else {
            return;
        };
        let app = app(&db.pool);
        let jwt = web_jwt("export@example.com");
        let (s, v) = call(&app, "POST", "/v1/keys", Some(&jwt), Some(json!({}))).await;
        assert!(s.is_success(), "{s}");
        let key = v["key"].as_str().unwrap().to_string();

        // Made-up sessions: corrected with a subagent, old with and without a model
        // split, and one the desktop app reported.
        let new = json!({ "session_id": "new", "project_path": "moth", "repo": "moth",
            "model": "claude-opus-5-5", "counting_version": 2,
            "input_tokens": 30, "cache_read_input_tokens": 5,
            "cache_creation_input_tokens": 7, "output_tokens": 9,
            "usage_buckets": [
                { "model": "claude-haiku-5-5", "subagent": true, "over_100k": true,
                  "input": 20, "cache_write_5m": 3, "output": 1 },
                { "model": "claude-opus-5-5", "input": 10, "cache_read": 5,
                  "cache_write_1h": 4, "output": 8 },
            ] });
        let old = json!({ "session_id": "old", "project_path": "moth", "repo": "moth",
            "model": "claude-opus-5-5", "input_tokens": 3, "output_tokens": 4,
            "model_usage": { "claude-opus-5-5": [1, 0, 0, 1], "claude-sonnet-5-5": [2, 0, 0, 3] } });
        let bare = json!({ "session_id": "bare", "project_path": "moth", "repo": "moth",
            "input_tokens": 6 });
        let desktop = json!({ "session_id": "desk", "project_path": "desktop", "repo": "desktop",
            "input_tokens": 2, "source": "desktop_mcp" });
        for body in [&new, &old, &bare, &desktop] {
            let (s, _) = call(
                &app,
                "POST",
                "/v1/telemetry",
                Some(&key),
                Some(body.clone()),
            )
            .await;
            assert_eq!(s, StatusCode::ACCEPTED);
        }
        let resets_at = (Utc::now() + chrono::Duration::hours(48)).timestamp();
        for body in [
            json!({}),
            json!({ "session_id": "new", "repo": "moth",
                "seven_day": { "used_percentage": 12.5, "resets_at": resets_at } }),
        ] {
            let (s, _) = call(&app, "POST", "/v1/limits", Some(&key), Some(body)).await;
            assert_eq!(s, StatusCode::ACCEPTED);
        }
        // Another account's rows never show up.
        let other = insert_user(&db.pool, "other@example.com").await;
        crate::db_tests::insert_session(&db.pool, other, "secret", 1).await;
        sqlx::query(
            "insert into limit_readings (user_id, limit_window, resets_at, session_id, repo, used_pct)
             values ($1, 'seven_day', now(), 'x', 'secret', 1)",
        )
        .bind(other)
        .execute(&db.pool)
        .await
        .unwrap();

        let (s, v) = call(
            &app,
            "GET",
            "/v1/export?format=json&since=all",
            Some(&jwt),
            None,
        )
        .await;
        assert_eq!(s, StatusCode::OK);
        let sessions = v["sessions"].as_array().unwrap();
        assert_eq!(sessions.len(), 4);
        let find = |id: &str| sessions.iter().find(|s| s["session_id"] == id).unwrap();
        assert_eq!(find("new")["old_estimate"], false);
        assert_eq!(
            find("new")["usage"],
            json!([
                { "model": "claude-opus-5-5", "subagent": false, "fast": false, "over_100k": false,
                  "input_tokens": 10, "output_tokens": 8, "cache_read_input_tokens": 5,
                  "cache_creation_5m_input_tokens": 0, "cache_creation_1h_input_tokens": 4 },
                { "model": "claude-haiku-5-5", "subagent": true, "fast": false, "over_100k": true,
                  "input_tokens": 20, "output_tokens": 1, "cache_read_input_tokens": 0,
                  "cache_creation_5m_input_tokens": 3, "cache_creation_1h_input_tokens": 0 },
            ])
        );
        assert_eq!(find("old")["old_estimate"], true);
        assert_eq!(find("old")["usage"].as_array().unwrap().len(), 2);
        assert_eq!(find("bare")["usage"][0]["model"], "unknown");
        assert_eq!(find("desk")["old_estimate"], false);
        assert_eq!(find("desk")["source"], "desktop_mcp");
        let readings = v["limit_readings"].as_array().unwrap();
        assert_eq!(readings.len(), 1);
        assert_eq!(readings[0]["limit_window"], "seven_day");
        assert_eq!(readings[0]["used_pct"], 12.5);

        let table = csv(&app, &jwt, "since=all").await;
        assert_eq!(table.lines().count(), 5);
        let new_line = table.lines().find(|l| l.starts_with("new,")).unwrap();
        assert!(
            new_line.starts_with("new,moth,claude-opus-5-5,30,9,5,7,"),
            "{new_line}"
        );
        assert!(new_line.ends_with(",false,claude_code_hook"), "{new_line}");
        assert!(table
            .lines()
            .any(|l| l.starts_with("old,") && l.ends_with(",true,claude_code_hook")));

        let table = csv(&app, &jwt, "since=all&data=models").await;
        // Header, new and old twice each, bare and desk once.
        assert_eq!(table.lines().count(), 7);
        assert!(
            table.contains(",claude-haiku-5-5,true,false,true,20,1,0,3,0,false,claude_code_hook\n"),
            "{table}"
        );

        let table = csv(&app, &jwt, "since=all&data=limits").await;
        assert_eq!(table.lines().count(), 2);
        assert!(table.contains(",seven_day,12.5,"), "{table}");
        assert!(table.ends_with(",new,moth\n"), "{table}");

        let (s, _) = call(&app, "GET", "/v1/export?data=nope", Some(&jwt), None).await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
        db.drop_db().await;
    }

    /// Where each stored column is in the JSON file (a JSON pointer into the
    /// export of `json_export_has_every_stored_field_of_the_caller_only`).
    const EXPORTED: &[(&str, &str, &str)] = &[
        ("users", "id", "/account/id"),
        ("users", "supabase_user_id", "/account/supabase_user_id"),
        ("users", "email", "/account/email"),
        ("users", "created_at", "/account/created_at"),
        ("users", "budget_usd", "/account/budget_usd"),
        ("users", "limits_on", "/account/limits_on"),
        ("users", "plan", "/account/plan"),
        ("users", "stripe_customer_id", "/account/stripe_customer_id"),
        (
            "users",
            "stripe_subscription_id",
            "/account/stripe_subscription_id",
        ),
        (
            "users",
            "subscription_status",
            "/account/subscription_status",
        ),
        ("api_keys", "id", "/api_keys/0/id"),
        ("api_keys", "label", "/api_keys/0/label"),
        ("api_keys", "created_at", "/api_keys/0/created_at"),
        ("api_keys", "revoked_at", "/api_keys/0/revoked_at"),
        ("repo_aliases", "repo", "/repo_groups/0/repo"),
        ("repo_aliases", "group_name", "/repo_groups/0/group_name"),
        ("repo_aliases", "created_at", "/repo_groups/0/created_at"),
        ("token_logs", "session_id", "/sessions/0/session_id"),
        ("token_logs", "repo", "/sessions/0/repo"),
        ("token_logs", "project_path", "/sessions/0/project_path"),
        ("token_logs", "input_tokens", "/sessions/0/input_tokens"),
        ("token_logs", "output_tokens", "/sessions/0/output_tokens"),
        (
            "token_logs",
            "cache_read_input_tokens",
            "/sessions/0/cache_read_input_tokens",
        ),
        (
            "token_logs",
            "cache_creation_input_tokens",
            "/sessions/0/cache_creation_input_tokens",
        ),
        ("token_logs", "model", "/sessions/0/model"),
        ("token_logs", "ended_at", "/sessions/0/ended_at"),
        ("token_logs", "created_at", "/sessions/0/created_at"),
        (
            "token_logs",
            "hook_overhead_tokens",
            "/sessions/0/hook_overhead_tokens",
        ),
        (
            "token_logs",
            "hook_overhead_breakdown",
            "/sessions/0/hook_overhead_breakdown/lint-hook",
        ),
        ("token_logs", "mcp_servers", "/sessions/0/mcp_servers/0"),
        ("token_logs", "mcp_calls", "/sessions/0/mcp_calls/moth-mcp"),
        (
            "token_logs",
            "baseline_tokens",
            "/sessions/0/baseline_tokens",
        ),
        ("token_logs", "turn_count", "/sessions/0/turn_count"),
        ("token_logs", "turn_usage", "/sessions/0/turn_usage/0/0"),
        (
            "token_logs",
            "model_usage",
            "/sessions/0/model_usage/claude-opus-5-5/0",
        ),
        ("token_logs", "source", "/sessions/0/source"),
        ("token_logs", "cli_version", "/sessions/0/cli_version"),
        (
            "token_logs",
            "counting_version",
            "/sessions/0/counting_version",
        ),
        ("token_logs", "usage_buckets", "/sessions/0/usage/0/model"),
        (
            "limit_readings",
            "limit_window",
            "/limit_readings/0/limit_window",
        ),
        ("limit_readings", "resets_at", "/limit_readings/0/resets_at"),
        (
            "limit_readings",
            "session_id",
            "/limit_readings/0/session_id",
        ),
        ("limit_readings", "repo", "/limit_readings/0/repo"),
        ("limit_readings", "used_pct", "/limit_readings/0/used_pct"),
        ("limit_readings", "created_at", "/limit_readings/0/read_at"),
    ];

    /// Stored, but not in the export, each with the reason.
    const LEFT_OUT: &[(&str, &str, &str)] = &[
        (
            "api_keys",
            "key_hash",
            "a login credential, not information about the person",
        ),
        (
            "api_keys",
            "key_prefix",
            "part of the secret; the file has the mask the settings page shows",
        ),
        ("api_keys", "user_id", "the same value as account.id"),
        ("repo_aliases", "user_id", "the same value as account.id"),
        ("token_logs", "user_id", "the same value as account.id"),
        ("limit_readings", "user_id", "the same value as account.id"),
        (
            "token_logs",
            "id",
            "a row number across all accounts; it would show how much others store",
        ),
        (
            "limit_readings",
            "id",
            "a row number across all accounts; it would show how much others store",
        ),
    ];

    /// An account with made-up data in every table; every name starts with `tag`.
    async fn full_account(app: &Router, db: &sqlx::PgPool, tag: &str) -> (String, String) {
        let email = format!("{tag}@example.com");
        let jwt = web_jwt(&email);
        let label = json!({ "label": format!("{tag} laptop") });
        let (s, v) = call(app, "POST", "/v1/keys", Some(&jwt), Some(label)).await;
        assert_eq!(s, StatusCode::CREATED);
        let key = v["key"].as_str().unwrap().to_string();
        let id = v["id"].as_str().unwrap().to_string();

        let repo = format!("{tag}-repo");
        let session = json!({ "session_id": format!("{tag}-session"), "project_path": repo,
            "repo": repo, "model": "claude-opus-5-5", "counting_version": 2,
            "input_tokens": 10, "cache_read_input_tokens": 5,
            "cache_creation_input_tokens": 4, "output_tokens": 8,
            "usage_buckets": [{ "model": "claude-opus-5-5", "input": 10, "cache_read": 5,
                "cache_write_1h": 4, "output": 8 }],
            "model_usage": { "claude-opus-5-5": [10, 5, 4, 8] },
            "hook_overhead_tokens": 6, "hook_overhead_breakdown": { "lint-hook": 6 },
            "mcp_servers": ["moth-mcp"], "mcp_calls": { "moth-mcp": 3 },
            "baseline_tokens": 7, "turn_count": 2,
            "turn_usage": [[4, 2, 4, 3], [6, 3, 0, 5]],
            "cli_version": "9.8.7", "ended_at": "2020-01-02T03:04:05Z" });
        let (s, _) = call(app, "POST", "/v1/telemetry", Some(&key), Some(session)).await;
        assert_eq!(s, StatusCode::ACCEPTED);
        let resets_at = (Utc::now() + chrono::Duration::hours(48)).timestamp();
        for body in [
            json!({}),
            json!({ "session_id": format!("{tag}-session"), "repo": repo,
                "seven_day": { "used_percentage": 12.5, "resets_at": resets_at } }),
        ] {
            let (s, _) = call(app, "POST", "/v1/limits", Some(&key), Some(body)).await;
            assert_eq!(s, StatusCode::ACCEPTED);
        }
        let budget = json!({ "budget_usd": 12.0 });
        let (s, _) = call(app, "PUT", "/v1/budget", Some(&jwt), Some(budget)).await;
        assert_eq!(s, StatusCode::OK);
        let user: uuid::Uuid = sqlx::query_scalar(
            "update users set stripe_customer_id = $2 || '-customer',
                    stripe_subscription_id = $2 || '-subscription', subscription_status = 'none'
              where email = $1 returning id",
        )
        .bind(&email)
        .bind(tag)
        .fetch_one(db)
        .await
        .unwrap();
        sqlx::query("insert into repo_aliases (user_id, repo, group_name) values ($1, $2, $3)")
            .bind(user)
            .bind(&repo)
            .bind(format!("{tag}-group"))
            .execute(db)
            .await
            .unwrap();
        let revoke = format!("/v1/keys/{id}/revoke");
        let (s, _) = call(app, "POST", &revoke, Some(&jwt), None).await;
        assert_eq!(s, StatusCode::NO_CONTENT);
        (jwt, key)
    }

    #[tokio::test]
    async fn json_export_has_every_stored_field_of_the_caller_only() {
        let Some(db) = migrated_db().await else {
            return;
        };
        let app = app(&db.pool);
        let (jwt, key) = full_account(&app, &db.pool, "mine").await;
        let (other_jwt, _) = full_account(&app, &db.pool, "other").await;
        let uri = "/v1/export?format=json&since=all";
        let (s, v) = call(&app, "GET", uri, Some(&jwt), None).await;
        assert_eq!(s, StatusCode::OK);

        for (table, column, pointer) in EXPORTED {
            let found = v.pointer(pointer).is_some_and(|x| !x.is_null());
            assert!(found, "{table}.{column} is not at {pointer}: {v:#}");
        }

        assert_eq!(v["account"]["email"], "mine@example.com");
        assert_eq!(v["account"]["budget_usd"], 12.0);
        assert_eq!(v["account"]["limits_on"], true);
        assert_eq!(v["api_keys"][0]["label"], "mine laptop");
        assert_eq!(v["repo_groups"][0]["repo"], "mine-repo");
        assert_eq!(v["repo_groups"][0]["group_name"], "mine-group");
        let session = &v["sessions"][0];
        assert_eq!(
            session["hook_overhead_breakdown"],
            json!({ "lint-hook": 6 })
        );
        assert_eq!(session["mcp_servers"], json!(["moth-mcp"]));
        assert_eq!(session["mcp_calls"], json!({ "moth-mcp": 3 }));
        assert_eq!(session["turn_usage"], json!([[4, 2, 4, 3], [6, 3, 0, 5]]));
        assert_eq!(
            session["model_usage"],
            json!({ "claude-opus-5-5": [10, 5, 4, 8] })
        );
        assert_eq!(session["baseline_tokens"], 7);
        assert_eq!(session["turn_count"], 2);
        assert_eq!(session["cli_version"], "9.8.7");
        assert_eq!(
            v["token_order"],
            json!([
                "input_tokens",
                "cache_read_input_tokens",
                "cache_creation_input_tokens",
                "output_tokens"
            ])
        );

        // Never the key, more of it than the settings page shows, or its hash.
        let text = v.to_string();
        assert!(!text.contains(&key[..11]), "{v:#}");
        assert!(!text.contains(&crate::hash_key(&key)), "{v:#}");

        // Each account gets its own rows, and nothing of the other one.
        for list in ["api_keys", "repo_groups", "sessions", "limit_readings"] {
            assert_eq!(v[list].as_array().unwrap().len(), 1, "{list}");
        }
        assert!(!text.contains("other"), "{v:#}");
        let (_, other) = call(&app, "GET", uri, Some(&other_jwt), None).await;
        assert_eq!(other["account"]["email"], "other@example.com");
        assert_ne!(other["account"]["id"], v["account"]["id"]);
        assert!(!other.to_string().contains("mine"), "{other:#}");

        // `since` limits the sessions and readings, not the account itself.
        let uri = "/v1/export?format=json&since=30d";
        let (_, recent) = call(&app, "GET", uri, Some(&jwt), None).await;
        assert_eq!(recent["sessions"], json!([]));
        assert_eq!(recent["api_keys"], v["api_keys"]);
        assert_eq!(recent["repo_groups"], v["repo_groups"]);
        db.drop_db().await;
    }

    /// A new column fails here until it is in the export or left out with a reason.
    #[tokio::test]
    async fn every_stored_column_is_exported_or_left_out_with_a_reason() {
        let Some(db) = migrated_db().await else {
            return;
        };
        let stored: Vec<(String, String)> = sqlx::query_as(
            "select c.table_name::text, c.column_name::text
               from information_schema.columns c
               join information_schema.tables t using (table_schema, table_name)
              where c.table_schema not in ('pg_catalog', 'information_schema')
                and t.table_type = 'BASE TABLE' and c.table_name <> '_sqlx_migrations'
              order by 1, 2",
        )
        .fetch_all(&db.pool)
        .await
        .unwrap();
        let mut listed: Vec<(String, String)> = EXPORTED
            .iter()
            .chain(LEFT_OUT)
            .map(|(table, column, _)| (table.to_string(), column.to_string()))
            .collect();
        listed.sort();
        assert_eq!(stored, listed);
        db.drop_db().await;
    }
}
