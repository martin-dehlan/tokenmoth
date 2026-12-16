//! The weekly and 5-hour limit per repo (#346), from the percentages Claude Code
//! passes to its status line.
//!
//! The percentages count for the whole Claude account, on every device and in
//! every Claude app. A repo's share is therefore an ESTIMATE: each increase goes
//! to the repo of the session that reported it, and what was used before a
//! session's first reading of a window belongs to no repo.

use crate::{
    auth_supabase_user, auth_user, bearer, clean_repo, has_separator, hides_username, internal,
    AppState, MAX_REPO_NAME_CHARS,
};
use axum::{extract::State, http::HeaderMap, http::StatusCode, Json};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use std::time::Instant;

type ApiError = (StatusCode, String);

const MAX_SESSION_ID_CHARS: usize = 200;
/// A window that ended longer ago than this is not shown any more.
const SHOW_ENDED_DAYS: i64 = 7;

#[derive(Deserialize)]
pub struct Window {
    used_percentage: f64,
    /// Unix seconds, as Claude Code passes it.
    resets_at: i64,
}

/// `POST /v1/limits`. Without a window it only turns the option on.
#[derive(Deserialize)]
pub struct Reading {
    #[serde(default)]
    session_id: String,
    #[serde(default)]
    repo: String,
    five_hour: Option<Window>,
    seven_day: Option<Window>,
}

fn bad(msg: &str) -> ApiError {
    (StatusCode::BAD_REQUEST, msg.to_string())
}

/// The window's percentage (one decimal) and its reset time to the minute: the
/// source is not exact to the second, and a window must keep one key.
fn check_window(
    w: &Window,
    longest: Duration,
    now: DateTime<Utc>,
) -> Result<(f64, DateTime<Utc>), ApiError> {
    if !w.used_percentage.is_finite() || w.used_percentage < 0.0 {
        return Err(bad("used_percentage must be 0 or more"));
    }
    let resets_at = w
        .resets_at
        .checked_add(30)
        .and_then(|s| DateTime::from_timestamp(s - s.rem_euclid(60), 0))
        .filter(|t| *t > now - Duration::hours(1) && *t < now + longest + Duration::hours(1))
        .ok_or_else(|| bad("resets_at is outside the window"))?;
    Ok((
        (w.used_percentage.min(100.0) * 10.0).round() / 10.0,
        resets_at,
    ))
}

fn rate_limit(st: &AppState, headers: &HeaderMap) -> Result<(), ApiError> {
    // Its own bucket: readings never use up the budget of /v1/telemetry.
    let bucket = format!("limits:{}", bearer(headers).unwrap_or_default());
    if st.rate.check(&bucket, Instant::now()) {
        Ok(())
    } else {
        Err((
            StatusCode::TOO_MANY_REQUESTS,
            "rate limit exceeded".to_string(),
        ))
    }
}

pub async fn post_reading(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(r): Json<Reading>,
) -> Result<StatusCode, ApiError> {
    rate_limit(&st, &headers)?;
    let user_id = auth_user(&st.db, &headers).await?;
    let now = Utc::now();
    let mut windows = Vec::new();
    if let Some(w) = &r.five_hour {
        windows.push(("five_hour", check_window(w, Duration::hours(5), now)?));
    }
    if let Some(w) = &r.seven_day {
        windows.push(("seven_day", check_window(w, Duration::days(7), now)?));
    }
    let sid = r.session_id.trim();
    let repo = clean_repo(&r.repo);
    if !windows.is_empty() {
        if sid.is_empty() || sid.chars().count() > MAX_SESSION_ID_CHARS {
            return Err(bad("session_id is required"));
        }
        if has_separator(sid) || hides_username(sid) {
            return Err(bad("session_id must be an id, not a path"));
        }
        if repo.chars().count() > MAX_REPO_NAME_CHARS {
            return Err(bad("repo is too long"));
        }
    }

    let mut tx = st.db.begin().await.map_err(internal)?;
    // Only the empty body turns it on. A reading that arrives after `limits off` (still on
    // its way, or from another machine) is dropped. The update is also the lock that puts
    // the readings of one account in order.
    let on: bool = sqlx::query_scalar(
        "update users set limits_on = limits_on or $2 where id = $1 returning limits_on",
    )
    .bind(user_id)
    .bind(windows.is_empty())
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    if !on {
        return Ok(StatusCode::ACCEPTED);
    }
    for (name, (pct, resets_at)) in windows {
        // Two reset times minutes apart are one window (windows are hours apart): it keeps
        // the time it was first seen with, else rounding could split it in two.
        sqlx::query(
            "insert into limit_readings (user_id, limit_window, resets_at, session_id, repo, used_pct)
             values ($1, $2, coalesce(
               (select resets_at from limit_readings
                where user_id = $1 and limit_window = $2
                  and resets_at between $3 - interval '5 minutes' and $3 + interval '5 minutes'
                order by id limit 1), $3), $4, $5, $6)
             on conflict do nothing",
        )
        .bind(user_id)
        .bind(name)
        .bind(resets_at)
        .bind(sid)
        .bind(&repo)
        .bind(pct)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    }
    tx.commit().await.map_err(internal)?;
    Ok(StatusCode::ACCEPTED)
}

/// `DELETE /v1/limits`: turns the option off and deletes every reading.
pub async fn delete_readings(
    State(st): State<AppState>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    rate_limit(&st, &headers)?;
    let user_id = auth_user(&st.db, &headers).await?;
    let mut tx = st.db.begin().await.map_err(internal)?;
    // The users row first, as in `post_reading`: same lock order.
    for sql in [
        "update users set limits_on = false where id = $1",
        "delete from limit_readings where user_id = $1",
    ] {
        sqlx::query(sql)
            .bind(user_id)
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
    }
    tx.commit().await.map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Serialize)]
struct RepoShare {
    repo: String,
    /// Percentage points of the limit, one decimal.
    pct: f64,
}

#[derive(Serialize)]
pub struct WindowOut {
    used_pct: f64,
    resets_at: DateTime<Utc>,
    repos: Vec<RepoShare>,
    /// The part of `used_pct` that belongs to no repo.
    other_pct: f64,
}

#[derive(Serialize)]
pub struct LimitsOut {
    on: bool,
    five_hour: Option<WindowOut>,
    seven_day: Option<WindowOut>,
}

/// One row per repo (group) of the newest window. `credit` is the increase over
/// everything seen in the window before; a session's first reading gets none,
/// because what came before it may be another app, another device or a time when
/// the option was off. A lower value (an idle session shows old numbers) gets none.
const SHARES_SQL: &str = "
with newest as (
  select resets_at from limit_readings
  where user_id = $1 and limit_window = $2 and resets_at > $3
  order by id desc limit 1
),
readings as (
  select r.repo, r.used_pct, r.resets_at,
         max(r.used_pct) over (order by r.id rows between unbounded preceding and 1 preceding) as seen,
         row_number() over (partition by r.session_id order by r.id) as nth
  from limit_readings r join newest n on n.resets_at = r.resets_at
  where r.user_id = $1 and r.limit_window = $2
)
select coalesce(a.group_name, r.repo) as repo,
       sum(case when r.nth > 1 then greatest(r.used_pct - r.seen, 0) else 0 end) as credit,
       max(max(r.used_pct)) over () as used_pct,
       max(r.resets_at) as resets_at
from readings r
left join repo_aliases a on a.user_id = $1 and a.repo = r.repo
group by 1
order by credit desc, 1";

async fn window(
    st: &AppState,
    user_id: uuid::Uuid,
    name: &str,
) -> Result<Option<WindowOut>, ApiError> {
    let rows: Vec<(String, f64, f64, DateTime<Utc>)> = sqlx::query_as(SHARES_SQL)
        .bind(user_id)
        .bind(name)
        .bind(Utc::now() - Duration::days(SHOW_ENDED_DAYS))
        .fetch_all(&st.db)
        .await
        .map_err(internal)?;
    let Some(&(_, _, used_pct, resets_at)) = rows.first() else {
        return Ok(None);
    };
    let tenth = |n: f64| (n * 10.0).round() / 10.0;
    let repos: Vec<RepoShare> = rows
        .into_iter()
        .map(|(repo, credit, _, _)| RepoShare {
            repo,
            pct: tenth(credit),
        })
        // A session outside any repo is sent as "unknown": that is no repo either.
        .filter(|r| r.pct > 0.0 && r.repo != "unknown")
        .collect();
    let other_pct = tenth((used_pct - repos.iter().map(|r| r.pct).sum::<f64>()).max(0.0));
    Ok(Some(WindowOut {
        used_pct,
        resets_at,
        repos,
        other_pct,
    }))
}

/// `GET /v1/limits`: the newest window of each kind, split by repo.
pub async fn get_limits(
    State(st): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<LimitsOut>, ApiError> {
    let (user_id, _) = auth_supabase_user(&st, &headers).await?;
    let on: bool = sqlx::query_scalar("select limits_on from users where id = $1")
        .bind(user_id)
        .fetch_one(&st.db)
        .await
        .map_err(internal)?;
    if !on {
        return Ok(Json(LimitsOut {
            on,
            five_hour: None,
            seven_day: None,
        }));
    }
    Ok(Json(LimitsOut {
        on,
        five_hour: window(&st, user_id, "five_hour").await?,
        seven_day: window(&st, user_id, "seven_day").await?,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db_tests::{app, call, migrated_db, web_jwt, TestDb};
    use axum::Router;
    use serde_json::{json, Value};

    #[test]
    fn check_window_rounds_and_rejects_nonsense() {
        let now = DateTime::from_timestamp(1_800_000_000, 0).unwrap();
        let check = |pct, at| {
            check_window(
                &Window {
                    used_percentage: pct,
                    resets_at: at,
                },
                Duration::hours(5),
                now,
            )
        };
        // The same window, one second apart.
        let minute = DateTime::from_timestamp(1_800_003_600, 0).unwrap();
        assert_eq!(check(12.34, 1_800_003_599).unwrap(), (12.3, minute));
        assert_eq!(check(12.35, 1_800_003_600).unwrap().1, minute);
        assert_eq!(
            check(100.4, 1_800_003_600).unwrap().0,
            100.0,
            "over the limit counts as full"
        );
        assert!(check(-1.0, 1_800_003_600).is_err());
        assert!(check(f64::NAN, 1_800_003_600).is_err());
        for at in [
            0,
            -1,
            i64::MAX,
            i64::MIN,
            1_800_003_600_000,
            1_800_000_000 + 7 * 3600,
        ] {
            assert!(check(1.0, at).is_err(), "{at}");
        }
    }

    /// The router, a dashboard JWT and a CLI key of one account.
    async fn account() -> Option<(TestDb, Router, String, String)> {
        let db = migrated_db().await?;
        let app = app(&db.pool);
        let jwt = web_jwt("limits@example.com");
        let (s, v) = call(&app, "POST", "/v1/keys", Some(&jwt), Some(json!({}))).await;
        assert!(s.is_success(), "{s}");
        let key = v["key"].as_str().unwrap().to_string();
        Some((db, app, jwt, key))
    }

    fn in_hours(h: i64) -> i64 {
        (Utc::now() + Duration::hours(h)).timestamp()
    }

    async fn weekly(app: &Router, key: &str, session: &str, repo: &str, pct: f64, resets_at: i64) {
        let body = json!({ "session_id": session, "repo": repo,
            "seven_day": { "used_percentage": pct, "resets_at": resets_at } });
        let (s, _) = call(app, "POST", "/v1/limits", Some(key), Some(body)).await;
        assert_eq!(s, StatusCode::ACCEPTED);
    }

    async fn turn_on(app: &Router, key: &str) {
        let (s, _) = call(app, "POST", "/v1/limits", Some(key), Some(json!({}))).await;
        assert_eq!(s, StatusCode::ACCEPTED);
    }

    async fn get(app: &Router, jwt: &str) -> Value {
        let (s, v) = call(app, "GET", "/v1/limits", Some(jwt), None).await;
        assert_eq!(s, StatusCode::OK);
        v
    }

    #[tokio::test]
    async fn off_until_turned_on_and_empty_until_a_reading() {
        let Some((db, app, jwt, key)) = account().await else {
            return;
        };
        let off = json!({ "on": false, "five_hour": null, "seven_day": null });
        assert_eq!(get(&app, &jwt).await, off);
        // A reading alone does not turn it on.
        weekly(&app, &key, "s0", "moth", 5.0, in_hours(48)).await;
        assert_eq!(get(&app, &jwt).await, off);
        turn_on(&app, &key).await;
        assert_eq!(
            get(&app, &jwt).await,
            json!({ "on": true, "five_hour": null, "seven_day": null })
        );

        weekly(&app, &key, "s1", "moth", 10.0, in_hours(48)).await;
        assert_eq!(get(&app, &jwt).await["seven_day"]["used_pct"], 10.0);
        let (s, _) = call(&app, "DELETE", "/v1/limits", Some(&key), None).await;
        assert_eq!(s, StatusCode::NO_CONTENT);
        // Still on its way, or from another machine.
        weekly(&app, &key, "s1", "moth", 11.0, in_hours(48)).await;
        assert_eq!(get(&app, &jwt).await, off);
        let left: i64 = sqlx::query_scalar("select count(*) from limit_readings")
            .fetch_one(&db.pool)
            .await
            .unwrap();
        assert_eq!(left, 0, "off deletes the readings");
        db.drop_db().await;
    }

    #[tokio::test]
    async fn increases_go_to_the_repo_that_reported_them() {
        let Some((db, app, jwt, key)) = account().await else {
            return;
        };
        turn_on(&app, &key).await;
        // The second after `end` rounds to the next minute.
        let end = in_hours(48) / 60 * 60 + 29;
        weekly(&app, &key, "a", "moth", 20.0, end).await; // used before: no repo
        weekly(&app, &key, "a", "moth", 25.0, end).await; // moth +5
        weekly(&app, &key, "b", "shop", 26.0, end).await; // first reading of b: no repo
        weekly(&app, &key, "b", "shop", 34.5, end + 1).await; // shop +8.5, same window
        weekly(&app, &key, "a", "moth", 24.0, end).await; // old number of an idle session
        weekly(&app, &key, "a", "moth", 36.5, end).await; // moth +2, not +12.5
        weekly(&app, &key, "a", "moth", 36.5, end).await; // sent twice
        weekly(&app, &key, "c", "unknown", 36.5, end).await;
        weekly(&app, &key, "c", "unknown", 37.5, end).await; // outside any repo: +1 for none
        let w = get(&app, &jwt).await["seven_day"].clone();
        assert_eq!(w["used_pct"], 37.5);
        assert_eq!(
            w["repos"],
            json!([{ "repo": "shop", "pct": 8.5 }, { "repo": "moth", "pct": 7.0 }])
        );
        assert_eq!(w["other_pct"], 22.0);

        // Repo groups fold the shares like every other view.
        let group = json!({ "group": "all", "repos": ["moth", "shop"] });
        let (s, _) = call(&app, "POST", "/v1/repo-groups", Some(&jwt), Some(group)).await;
        assert!(s.is_success(), "{s}");
        let w = get(&app, &jwt).await["seven_day"].clone();
        assert_eq!(w["repos"], json!([{ "repo": "all", "pct": 15.5 }]));
        db.drop_db().await;
    }

    #[tokio::test]
    async fn a_new_window_starts_from_zero_and_old_ones_disappear() {
        let Some((db, app, jwt, key)) = account().await else {
            return;
        };
        turn_on(&app, &key).await;
        weekly(&app, &key, "a", "moth", 80.0, in_hours(1)).await;
        weekly(&app, &key, "a", "moth", 90.0, in_hours(1)).await;
        weekly(&app, &key, "a", "moth", 1.0, in_hours(160)).await;
        weekly(&app, &key, "a", "moth", 3.0, in_hours(160)).await;
        let w = get(&app, &jwt).await["seven_day"].clone();
        assert_eq!(
            (&w["used_pct"], &w["other_pct"]),
            (&json!(3.0), &json!(1.0))
        );
        sqlx::query("update limit_readings set resets_at = resets_at - interval '30 days'")
            .execute(&db.pool)
            .await
            .unwrap();
        assert_eq!(get(&app, &jwt).await["seven_day"], Value::Null);
        db.drop_db().await;
    }

    #[tokio::test]
    async fn readings_are_private_checked_and_path_free() {
        let Some((db, app, jwt, key)) = account().await else {
            return;
        };
        turn_on(&app, &key).await;
        let end = in_hours(2);
        let body = |sid: &str, repo: &str, pct: f64, at: i64| json!({ "session_id": sid, "repo": repo, "five_hour": { "used_percentage": pct, "resets_at": at } });
        for (token, b, want) in [
            (None, body("a", "moth", 1.0, end), 401),
            (Some("tm_wrong"), body("a", "moth", 1.0, end), 401),
            (Some(key.as_str()), body("", "moth", 1.0, end), 400),
            (
                Some(key.as_str()),
                body("/Users/moth/x", "moth", 1.0, end),
                400,
            ),
            (Some(key.as_str()), body("a", "moth", -1.0, end), 400),
            (
                Some(key.as_str()),
                body("a", "moth", 1.0, in_hours(48)),
                400,
            ),
            (
                Some(key.as_str()),
                body("a", &"m".repeat(300), 1.0, end),
                400,
            ),
        ] {
            let (s, _) = call(&app, "POST", "/v1/limits", token, Some(b)).await;
            assert_eq!(s.as_u16(), want);
        }
        assert_eq!(
            get(&app, &jwt).await["on"],
            false,
            "a refused reading turns nothing on"
        );

        for (sid, repo) in [("a", "/Users/moth/secret/app"), ("b", "/Users/moth")] {
            for pct in [1.0, 2.0] {
                let (s, _) = call(
                    &app,
                    "POST",
                    "/v1/limits",
                    Some(&key),
                    Some(body(sid, repo, pct, end)),
                )
                .await;
                assert_eq!(s, StatusCode::ACCEPTED);
            }
        }
        let repos: Vec<String> =
            sqlx::query_scalar("select distinct repo from limit_readings order by 1")
                .fetch_all(&db.pool)
                .await
                .unwrap();
        assert_eq!(repos, ["app", "unknown"]);

        // Another account sees nothing of it, and deleting the account deletes it.
        assert_eq!(get(&app, &web_jwt("other@example.com")).await["on"], false);
        let (s, _) = call(&app, "DELETE", "/v1/me", Some(&jwt), None).await;
        assert_eq!(s, StatusCode::NO_CONTENT);
        let left: i64 = sqlx::query_scalar("select count(*) from limit_readings")
            .fetch_one(&db.pool)
            .await
            .unwrap();
        assert_eq!(left, 0);
        db.drop_db().await;
    }
}
