//! `GET /v1/export`: the user's data as a download (#29, #372).
//!
//! `format=json` is one file: the sessions, each with its usage split, and the
//! limit readings; it ignores `data`. A CSV file holds one table, picked with `data`:
//! `sessions` (default), `models` (one line per session, model and price
//! condition) or `limits`.

use crate::{auth_supabase_user, internal, parse_since, usage, AppState};
use axum::{
    extract::{Query, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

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

#[derive(Serialize)]
struct ExportFile {
    sessions: Vec<Session>,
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
    st: &AppState,
    user_id: uuid::Uuid,
    cutoff: Option<DateTime<Utc>>,
) -> Result<Vec<Session>, sqlx::Error> {
    let rows = usage::export_rows(&st.db, user_id, cutoff).await?;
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
    st: &AppState,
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
    .fetch_all(&st.db)
    .await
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
        let file = ExportFile {
            sessions: sessions(&st, user_id, cutoff).await.map_err(internal)?,
            limit_readings: limit_readings(&st, user_id, cutoff)
                .await
                .map_err(internal)?,
        };
        let name = "attachment; filename=\"tokenmoth-export.json\"";
        return Ok(([(header::CONTENT_DISPOSITION, name)], Json(file)).into_response());
    }

    let (name, csv) = match q.data.as_deref().unwrap_or("sessions") {
        "sessions" => (
            "attachment; filename=\"tokenmoth-export.csv\"",
            sessions_csv(&sessions(&st, user_id, cutoff).await.map_err(internal)?),
        ),
        "models" => (
            "attachment; filename=\"tokenmoth-export-models.csv\"",
            models_csv(&sessions(&st, user_id, cutoff).await.map_err(internal)?),
        ),
        "limits" => (
            "attachment; filename=\"tokenmoth-export-limits.csv\"",
            limits_csv(
                &limit_readings(&st, user_id, cutoff)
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
}
