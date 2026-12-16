use axum::{
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tower_http::cors::CorsLayer;
use tower_http::trace::TraceLayer;

/// Max telemetry body size. The per-turn usage series (#152) is capped at 360
/// points CLI-side (~10 KB worst case); 64 KB leaves comfortable headroom.
const MAX_BODY_BYTES: usize = 64 * 1024;

#[derive(Clone)]
struct AppState {
    db: PgPool,
    rate: Arc<RateLimiter>,
    // Supabase JWKS public keys (kid → key) for ES256 token verification.
    jwks: Arc<Vec<(String, jsonwebtoken::DecodingKey)>>,
    // Require a live row in Supabase's `auth.sessions` for every dashboard JWT,
    // so a session revoked on the server stops working before its JWT expires.
    // On whenever Supabase auth is configured (see `build_app`).
    check_sessions: bool,
    // Supabase Auth admin API, so `DELETE /v1/me` also removes the sign-in
    // user (#328). Set whenever Supabase auth is configured (see `build_app`).
    auth_admin: Option<Arc<AuthAdmin>>,
}

/// Supabase Auth admin API (GoTrue) behind the project's secret key. Server
/// side only: the key bypasses RLS and is never logged or sent to a client.
/// No `Debug`, so the key can't end up in a log line by accident.
struct AuthAdmin {
    /// `SUPABASE_URL` without a trailing slash.
    base: String,
    /// `SUPABASE_SECRET_KEY`: an `sb_secret_...` key or the legacy
    /// `service_role` JWT.
    key: String,
    http: reqwest::Client,
}

/// Why the Auth admin API did not do what was asked. Carries no key and no
/// response body, so it is safe to log.
#[derive(Debug)]
enum AuthAdminError {
    Unreachable(String),
    Status(u16),
    BadConfig,
}

impl AuthAdminError {
    /// Worth another try: the network or Supabase itself, not the request or
    /// the key.
    fn transient(&self) -> bool {
        match self {
            AuthAdminError::Unreachable(_) => true,
            AuthAdminError::Status(s) => *s >= 500 || *s == 429,
            AuthAdminError::BadConfig => false,
        }
    }
}

/// Pauses before the 2nd and 3rd attempt of an Auth user delete.
const AUTH_DELETE_BACKOFF_MS: [u64; 2] = [250, 1000];

impl std::fmt::Display for AuthAdminError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AuthAdminError::Unreachable(e) => write!(f, "auth admin API unreachable: {e}"),
            AuthAdminError::Status(s) => write!(f, "auth admin API answered {s}"),
            AuthAdminError::BadConfig => write!(
                f,
                "SUPABASE_URL or SUPABASE_SECRET_KEY cannot form a request"
            ),
        }
    }
}

impl AuthAdmin {
    fn new(base: &str, key: &str) -> Self {
        Self {
            base: base.trim_end_matches('/').to_string(),
            key: key.to_string(),
            http: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(10))
                // A redirect would carry the `apikey` header to another host.
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .expect("reqwest client"),
        }
    }

    /// `SUPABASE_URL` and `SUPABASE_SECRET_KEY`, both non-empty, or `None`.
    fn from_env(var: impl Fn(&str) -> Option<String>) -> Option<Self> {
        let get = |k: &str| var(k).filter(|v| !v.trim().is_empty());
        Some(Self::new(
            &get("SUPABASE_URL")?,
            get("SUPABASE_SECRET_KEY")?.trim(),
        ))
    }

    fn user_url(&self, uid: uuid::Uuid) -> String {
        format!("{}/auth/v1/admin/users/{uid}", self.base)
    }

    /// The key goes on `apikey` and as bearer: the gateway takes an
    /// `sb_secret_...` key on `apikey` (and swaps the bearer for a service_role
    /// JWT); the legacy service_role JWT needs the bearer.
    fn send(&self, req: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        req.header("apikey", &self.key).bearer_auth(&self.key)
    }

    /// Delete the Supabase Auth user `uid` for good (no soft delete), which
    /// also ends its sessions and removes its linked identities. A user that
    /// is already gone counts as deleted, so a retry after a partial failure
    /// finishes the job. Transient failures are retried twice with a short
    /// pause before the error goes back to the caller.
    async fn delete_user(&self, uid: uuid::Uuid) -> Result<(), AuthAdminError> {
        let mut attempt = 0;
        loop {
            match self.delete_user_once(uid).await {
                Err(e) if e.transient() && attempt < AUTH_DELETE_BACKOFF_MS.len() => {
                    tracing::warn!(error = %e, attempt, "auth user delete failed, retrying");
                    tokio::time::sleep(std::time::Duration::from_millis(
                        AUTH_DELETE_BACKOFF_MS[attempt],
                    ))
                    .await;
                    attempt += 1;
                }
                r => return r,
            }
        }
    }

    async fn delete_user_once(&self, uid: uuid::Uuid) -> Result<(), AuthAdminError> {
        let res = self
            .send(self.http.delete(self.user_url(uid)))
            .json(&serde_json::json!({ "should_soft_delete": false }))
            .send()
            .await
            .map_err(send_error)?;
        match res.status().as_u16() {
            200..=299 => Ok(()),
            404 if user_not_found(res).await => Ok(()),
            s => Err(AuthAdminError::Status(s)),
        }
    }

    /// Startup probe: the key is accepted by the admin API. Looks up the nil
    /// user id, which never exists, so no user record is read: an accepted key
    /// gets 404 `user_not_found`, a publishable or wrong key 401/403.
    async fn probe(&self) -> Result<(), AuthAdminError> {
        let res = self
            .send(self.http.get(self.user_url(uuid::Uuid::nil())))
            .send()
            .await
            .map_err(send_error)?;
        match res.status().as_u16() {
            404 if user_not_found(res).await => Ok(()),
            s => Err(AuthAdminError::Status(s)),
        }
    }
}

/// A request that never got an answer. One reqwest cannot even build
/// (`SUPABASE_URL` without a scheme, a key with a line break inside) is a
/// config error, not an outage.
fn send_error(e: reqwest::Error) -> AuthAdminError {
    if e.is_builder() {
        AuthAdminError::BadConfig
    } else {
        AuthAdminError::Unreachable(e.without_url().to_string())
    }
}

/// A 404 from GoTrue's "no such user", not from a wrong URL or path. The
/// default error shape names it `error_code`; the 2024-01-01 API version `code`.
async fn user_not_found(res: reqwest::Response) -> bool {
    res.json::<serde_json::Value>()
        .await
        .is_ok_and(|b| b["error_code"] == "user_not_found" || b["code"] == "user_not_found")
}

/// Per-key token-bucket rate limiter (in-memory). Smooths bursts and caps a
/// runaway hook from flooding ingest. Keyed by API key.
struct RateLimiter {
    capacity: f64,
    refill_per_sec: f64,
    buckets: Mutex<HashMap<String, (f64, Instant)>>,
}

impl RateLimiter {
    fn per_minute(rpm: f64) -> Self {
        Self {
            capacity: rpm.max(1.0),
            refill_per_sec: rpm.max(1.0) / 60.0,
            buckets: Mutex::new(HashMap::new()),
        }
    }

    /// Returns true if a request is allowed (and consumes one token).
    fn check(&self, key: &str, now: Instant) -> bool {
        let mut b = self.buckets.lock().unwrap();
        let entry = b.entry(key.to_string()).or_insert((self.capacity, now));
        let elapsed = now.saturating_duration_since(entry.1).as_secs_f64();
        entry.0 = (entry.0 + elapsed * self.refill_per_sec).min(self.capacity);
        entry.1 = now;
        if entry.0 >= 1.0 {
            entry.0 -= 1.0;
            true
        } else {
            false
        }
    }
}

/// Payload built by `tokenmoth report` (NOT the raw Claude Code hook payload —
/// the hook payload carries no token counts; the CLI aggregates them from the
/// session transcript before POSTing here). See AUDIT.md, finding 1.
#[derive(Deserialize)]
struct Telemetry {
    session_id: String,
    project_path: String,
    #[serde(default)]
    repo: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    input_tokens: i64,
    #[serde(default)]
    output_tokens: i64,
    #[serde(default)]
    cache_read_input_tokens: i64,
    #[serde(default)]
    cache_creation_input_tokens: i64,
    #[serde(default)]
    hook_overhead_tokens: i64,
    #[serde(default)]
    hook_overhead_breakdown: serde_json::Value,
    /// Optional real session end time. Live reports omit it (server stamps now());
    /// `tokenmoth backfill` sends it so re-ingesting old sessions keeps the
    /// original timeline instead of collapsing everything to now() (#102 backfill).
    #[serde(default)]
    ended_at: Option<DateTime<Utc>>,
    /// MCP server names active for the session's project — names only (#106).
    #[serde(default)]
    mcp_servers: Vec<String>,
    /// Tool invocations per MCP server name (#153). Counts only.
    #[serde(default)]
    mcp_calls: HashMap<String, i64>,
    /// Per-model token totals [input, cache_read, cache_creation, output] keyed
    /// by model name (#model-breakdown). Lets the breakdown show every model a
    /// session used, not just the last-seen one. Names + counts only.
    #[serde(default)]
    model_usage: HashMap<String, [i64; 4]>,
    /// First API call's context size (input + cache_read + cache_creation) —
    /// the measured per-turn setup cost (#152).
    #[serde(default)]
    baseline_tokens: i64,
    /// Real number of API calls in the session (#152). Also marks rows
    /// ingested by a CLI that knows about mcp_calls (turn_count > 0).
    #[serde(default)]
    turn_count: i64,
    /// Per-call usage [[input, cache_read, cache_creation, output], ...],
    /// downsampled CLI-side to ≤360 points (#152).
    #[serde(default)]
    turn_usage: Vec<[i64; 4]>,
    /// Where the session came from: "claude_code_hook" (default) or
    /// "desktop_mcp" (#82). Omitted by older clients → defaults hook-side.
    #[serde(default)]
    source: Option<String>,
    /// Version of the CLI that sent this, `x.y.z` (#345). Omitted by CLIs up to
    /// 0.1.9; another shape is stored as null, never refused.
    #[serde(default)]
    cli_version: Option<serde_json::Value>,
}

impl Telemetry {
    /// Privacy guard for older or foreign clients (#349): every name field that
    /// holds a path is reduced to its last segment before anything is stored or
    /// sent on. `session_id` is not reduced (ids would collide), `ingest` refuses
    /// a path there.
    fn without_paths(mut self) -> Self {
        // An absent repo falls back to the project (#217).
        self.repo = Some(clean_repo(
            self.repo
                .as_deref()
                .filter(|r| !r.is_empty())
                .unwrap_or(&self.project_path),
        ));
        self.project_path = clean_repo(&self.project_path);
        self.model = self.model.as_deref().map(clean_name);
        self.source = self.source.as_deref().map(clean_name);
        for s in &mut self.mcp_servers {
            *s = clean_name(s);
        }
        self.mcp_calls = clean_keys(self.mcp_calls, |a, b| *a = a.saturating_add(b));
        self.model_usage = clean_keys(self.model_usage, |a, b| {
            a.iter_mut()
                .zip(b)
                .for_each(|(x, y)| *x = x.saturating_add(y))
        });
        // Only `{name: count}` is kept, the shape the dashboard reads.
        let breakdown: HashMap<String, i64> = match self.hook_overhead_breakdown {
            serde_json::Value::Object(m) => m
                .into_iter()
                .filter_map(|(k, v)| Some((k, v.as_i64()?)))
                .collect(),
            _ => HashMap::new(),
        };
        self.hook_overhead_breakdown =
            serde_json::json!(clean_keys(breakdown, |a, b| *a = a.saturating_add(b)));
        self
    }
}

/// `x.y.z` with 1 to 4 digits each, the shape `token_logs.cli_version` accepts.
fn is_cli_version(v: &str) -> bool {
    v.split('.').count() == 3
        && v.split('.')
            .all(|p| (1..=4).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit()))
}

fn init_tracing() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "tokenmoth_api=info,tower_http=info".into()),
        )
        .init();
}

/// Build the fully-wired router. DB pool has the prepared-statement cache OFF for
/// Supabase's session pooler (`:5432`); transaction mode is not supported. Runs
/// migrations + optional bootstrap.
async fn build_app() -> anyhow::Result<Router> {
    use sqlx::postgres::PgConnectOptions;
    use std::str::FromStr;

    let db_url = std::env::var("DATABASE_URL").expect("DATABASE_URL not set");
    let connect_opts = PgConnectOptions::from_str(&db_url)?.statement_cache_capacity(0);
    // Supabase session pooler caps total clients at 15 → EMAXCONNSESSION when
    // exceeded. Keep the pool small (override with TOKENMOTH_DB_MAX_CONN) and
    // release idle connections fast so slots recycle.
    let max_conn: u32 = std::env::var("TOKENMOTH_DB_MAX_CONN")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1);
    let db = PgPoolOptions::new()
        .max_connections(max_conn)
        .min_connections(0)
        .acquire_timeout(std::time::Duration::from_secs(10))
        .idle_timeout(std::time::Duration::from_secs(8))
        .max_lifetime(std::time::Duration::from_secs(60))
        .connect_with(connect_opts)
        .await?;

    sqlx::migrate!("../../migrations").run(&db).await?;

    // Optional single-user bootstrap: self-seed a user + API key on startup.
    if let Ok(key) = std::env::var("TOKENMOTH_BOOTSTRAP_KEY") {
        if !key.is_empty() {
            let email = std::env::var("TOKENMOTH_BOOTSTRAP_EMAIL")
                .unwrap_or_else(|_| "me@tokenmoth.local".to_string());
            bootstrap_key(&db, &key, &email).await?;
            tracing::info!("bootstrapped api key for {email}");
        }
    }

    let rpm: f64 = std::env::var("TOKENMOTH_RATE_PER_MIN")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(120.0);

    let jwks = load_jwks().await;
    tracing::info!("loaded {} JWKS key(s)", jwks.len());

    // Supabase auth configured → the session check is on, and the API refuses
    // to start when it can't read `auth.sessions`: a failed start keeps the
    // previous deployment serving, where a failing check would break every
    // dashboard request. It assumes `DATABASE_URL` is the database of the same
    // Supabase project that issues the JWTs; the probe can't tell. A self-hosted
    // API without Supabase (docker compose, CLI keys only) sets neither.
    let check_sessions = session_check_wanted(|k| std::env::var(k).ok());
    if check_sessions {
        sessions_readable(&db)
            .await
            .map_err(|e| anyhow::anyhow!("cannot read auth.sessions for the session check: {e}"))?;
    }

    // Supabase auth configured → account deletion must also delete the sign-in
    // user (#328), so the API refuses to start on a config error (missing vars,
    // a key the admin API refuses), for the same reason as above: the previous
    // deployment keeps serving. A Supabase outage is no config error: the API
    // starts (ingest keeps working) and a delete answers 502 until Auth is back.
    let auth_admin = if check_sessions {
        let admin = AuthAdmin::from_env(|k| std::env::var(k).ok()).ok_or_else(|| {
            anyhow::anyhow!(
                "SUPABASE_URL and SUPABASE_SECRET_KEY must be set to delete sign-in users"
            )
        })?;
        match admin.probe().await {
            Ok(()) => {}
            Err(e) if e.transient() => {
                tracing::warn!(error = %e, "auth admin API probe failed; starting anyway")
            }
            Err(e) => {
                return Err(anyhow::anyhow!(
                    "check SUPABASE_URL and SUPABASE_SECRET_KEY: {e}"
                ))
            }
        }
        Some(Arc::new(admin))
    } else {
        None
    };

    let state = AppState {
        db,
        rate: Arc::new(RateLimiter::per_minute(rpm)),
        jwks: Arc::new(jwks),
        check_sessions,
        auth_admin,
    };
    Ok(router(state))
}

/// Every route + middleware over a ready `AppState`. Split from `build_app` so
/// the DB integration tests (`db_tests`) drive the real router.
fn router(state: AppState) -> Router {
    Router::new()
        .route("/health", get(|| async { "ok" }))
        .route("/v1/telemetry", post(ingest))
        .route("/v1/repos", get(list_repos))
        .route("/v1/repos/:name/series", get(repo_series))
        .route(
            "/v1/repo-groups",
            get(list_repo_groups).post(create_repo_group),
        )
        .route(
            "/v1/repo-groups/:group",
            axum::routing::delete(delete_repo_group),
        )
        // The static path wins over `:group`, so it also answers DELETE for a
        // group that is literally named "suggestions".
        .route(
            "/v1/repo-groups/suggestions",
            get(suggest_repo_groups).delete(|st, headers, q| {
                delete_repo_group(st, headers, Path("suggestions".to_string()), q)
            }),
        )
        .route("/v1/series", get(account_series))
        .route("/v1/dashboard", get(dashboard))
        .route("/v1/sessions", get(list_sessions))
        .route("/v1/session/:id", get(get_session))
        .route("/v1/models", get(list_models))
        .route("/v1/trends", get(trends))
        .route("/v1/export", get(export))
        .route("/v1/keys", get(list_keys).post(create_key))
        .route("/v1/keys/:id/revoke", post(revoke_key))
        .route("/v1/me", get(me).delete(delete_me))
        .route("/v1/budget", get(get_budget).put(put_budget))
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        .layer(TraceLayer::new_for_http())
        .layer(CorsLayer::permissive())
        .with_state(state)
}

/// Long-running HTTP server (local, docker-compose, Render).
#[tokio::main]
async fn main() -> anyhow::Result<()> {
    init_tracing();
    let app = build_app().await?;
    let addr: std::net::SocketAddr = std::env::var("BIND_ADDR")
        .unwrap_or_else(|_| "0.0.0.0:8080".into())
        .parse()?;
    tracing::info!("tokenmoth-api listening on {addr}");
    let listener = tokio::net::TcpListener::bind(addr).await?;
    axum::serve(listener, app).await?;
    Ok(())
}

/// Idempotently ensure a user + API key exist (single-user bootstrap).
async fn bootstrap_key(db: &PgPool, key: &str, email: &str) -> anyhow::Result<()> {
    let user_id: uuid::Uuid = sqlx::query_scalar(
        "insert into users (email) values ($1)
         on conflict (email) do update set email = excluded.email
         returning id",
    )
    .bind(email)
    .fetch_one(db)
    .await?;
    sqlx::query(
        "insert into api_keys (key_hash, key_prefix, user_id, label) values ($1, $2, $3, 'bootstrap')
         on conflict (key_hash) do nothing",
    )
    .bind(hash_key(key))
    .bind(key_prefix(key))
    .bind(user_id)
    .execute(db)
    .await?;
    Ok(())
}

/// sha256 of an API key, lowercase hex — the only form ever stored (audit:
/// plaintext key storage).
fn hash_key(key: &str) -> String {
    hex_lower(&Sha256::digest(key.as_bytes()))
}

/// Display prefix stored alongside the hash: `tm_` + first 8 chars of the body.
fn key_prefix(key: &str) -> String {
    key.chars().take(11).collect()
}

async fn ingest(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(t): Json<Telemetry>,
) -> Result<StatusCode, (StatusCode, String)> {
    // Rate-limit before the DB hit (also throttles unauthenticated floods).
    let key = bearer(&headers).unwrap_or_default();
    let bucket = if key.is_empty() { "anon" } else { key.as_str() };
    if !st.rate.check(bucket, Instant::now()) {
        return Err((
            StatusCode::TOO_MANY_REQUESTS,
            "rate limit exceeded".to_string(),
        ));
    }

    // Auth via Authorization: Bearer <key> — never via query string (audit finding 3).
    let user_id = auth_user(&st.db, &headers).await?;

    // Validate payload (audit finding 1: never trust client-supplied counts blindly).
    // "unknown" is the historical CLI fallback session id — it collides globally
    // across users (session_id is unique table-wide), so reject it like empty.
    let sid = t.session_id.trim();
    if sid.is_empty() || sid == "unknown" {
        return Err((
            StatusCode::BAD_REQUEST,
            "session_id is required".to_string(),
        ));
    }
    if has_separator(sid) || hides_username(sid) {
        return Err((
            StatusCode::BAD_REQUEST,
            "session_id must be an id, not a path".to_string(),
        ));
    }
    if t.input_tokens < 0
        || t.output_tokens < 0
        || t.cache_read_input_tokens < 0
        || t.cache_creation_input_tokens < 0
        || t.hook_overhead_tokens < 0
        || t.baseline_tokens < 0
        || t.turn_count < 0
        || t.model_usage.values().any(|v| v.iter().any(|&n| n < 0))
    {
        return Err((
            StatusCode::BAD_REQUEST,
            "token counts must be non-negative".to_string(),
        ));
    }

    let t = t.without_paths();

    // Idempotent per session_id (audit finding 5): re-fired SessionEnd updates
    // the row instead of double-counting cost.
    let res = sqlx::query(
        r#"
        insert into token_logs
          (user_id, session_id, repo, project_path, input_tokens, output_tokens,
           cache_read_input_tokens, cache_creation_input_tokens, model, hook_overhead_tokens,
           hook_overhead_breakdown, ended_at, mcp_servers, mcp_calls, baseline_tokens,
           turn_count, turn_usage, model_usage, source, cli_version)
        values ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11, coalesce($12, now()), $13,$14,$15,$16,$17,$18,$19,$20)
        on conflict (session_id) do update set
           input_tokens                = excluded.input_tokens,
           output_tokens               = excluded.output_tokens,
           cache_read_input_tokens     = excluded.cache_read_input_tokens,
           cache_creation_input_tokens = excluded.cache_creation_input_tokens,
           hook_overhead_tokens        = excluded.hook_overhead_tokens,
           hook_overhead_breakdown      = excluded.hook_overhead_breakdown,
           repo                         = excluded.repo,
           project_path                 = excluded.project_path,
           model                        = excluded.model,
           mcp_servers                  = excluded.mcp_servers,
           mcp_calls                    = excluded.mcp_calls,
           baseline_tokens              = excluded.baseline_tokens,
           turn_count                   = excluded.turn_count,
           turn_usage                   = excluded.turn_usage,
           model_usage                  = excluded.model_usage,
           source                       = excluded.source,
           cli_version                  = excluded.cli_version,
           -- live reports ($12 NULL) → now() (unchanged); backfill keeps real end time
           ended_at                     = coalesce($12, now())
        -- Owner guard: session_id is globally unique, so a conflict from a
        -- DIFFERENT user (e.g. a shared/synced ~/.claude across two accounts)
        -- must NOT overwrite or re-attribute the first owner's row. The filter
        -- updates 0 rows in that case; we treat it as a benign no-op below.
        where token_logs.user_id = excluded.user_id
        "#,
    )
    .bind(user_id)
    .bind(&t.session_id)
    .bind(&t.repo)
    .bind(&t.project_path)
    .bind(t.input_tokens)
    .bind(t.output_tokens)
    .bind(t.cache_read_input_tokens)
    .bind(t.cache_creation_input_tokens)
    .bind(&t.model)
    .bind(t.hook_overhead_tokens)
    .bind(sqlx::types::Json(&t.hook_overhead_breakdown))
    .bind(t.ended_at)
    .bind(sqlx::types::Json(&t.mcp_servers))
    .bind(sqlx::types::Json(&t.mcp_calls))
    .bind(t.baseline_tokens)
    .bind(t.turn_count)
    .bind(sqlx::types::Json(&t.turn_usage))
    .bind(sqlx::types::Json(&t.model_usage))
    .bind(t.source.clone().unwrap_or_else(|| "claude_code_hook".to_string()))
    .bind(
        t.cli_version
            .as_ref()
            .and_then(|v| v.as_str())
            .filter(|v| is_cli_version(v)),
    )
    .execute(&st.db)
    .await
    .map_err(internal)?;

    // 0 rows affected on conflict → the session_id already belongs to another
    // user and the owner guard rejected the write. Return success without
    // leaking that the id exists (and skip the analytics event — nothing was
    // ingested for this caller).
    if res.rows_affected() == 0 {
        tracing::warn!(
            session_id = %t.session_id,
            user_id = %user_id,
            "ingest rejected: session_id owned by another user (owner guard)"
        );
        return Ok(StatusCode::ACCEPTED);
    }

    // Product analytics: ingestion milestone (#26). Fire-and-forget, env-gated.
    posthog_capture(
        user_id.to_string(),
        "session_tracked",
        session_tracked_props(&t),
    );

    Ok(StatusCode::ACCEPTED)
}

/// What `session_tracked` sends to PostHog. No repo name: it never goes to
/// analytics (owner decision on #230).
fn session_tracked_props(t: &Telemetry) -> serde_json::Value {
    serde_json::json!({
        "model": t.model,
        "input_tokens": t.input_tokens,
        "output_tokens": t.output_tokens,
        "cache_read_input_tokens": t.cache_read_input_tokens,
        "cache_creation_input_tokens": t.cache_creation_input_tokens,
    })
}

/// Fire-and-forget PostHog event capture (#26). No-op unless POSTHOG_KEY is set;
/// never blocks or fails the request.
fn posthog_capture(distinct_id: String, event: &'static str, properties: serde_json::Value) {
    let key = match std::env::var("POSTHOG_KEY") {
        Ok(k) if !k.is_empty() => k,
        _ => return,
    };
    let host =
        std::env::var("POSTHOG_HOST").unwrap_or_else(|_| "https://eu.i.posthog.com".to_string());
    tokio::spawn(async move {
        let body = serde_json::json!({
            "api_key": key,
            "event": event,
            "distinct_id": distinct_id,
            "properties": properties,
        });
        let _ = reqwest::Client::new()
            .post(format!("{}/capture/", host.trim_end_matches('/')))
            .json(&body)
            .send()
            .await;
    });
}

// ---- GET /v1/repos : per-repo rollups for the dashboard -------------------

/// Blended Claude Opus price, USD per 1M tokens. Authoritative here so the
/// frontend never has to know pricing (issue #2).
struct Price;
impl Price {
    const INPUT: f64 = 5.0;
    const OUTPUT: f64 = 25.0;
    const CACHE_READ: f64 = 0.5;
    const CACHE_WRITE: f64 = 6.25;
}

/// Estimated USD cost from raw token sums, rounded to cents.
fn cost_usd(input: i64, output: i64, cache_read: i64, cache_creation: i64) -> f64 {
    let c = (input as f64 * Price::INPUT
        + output as f64 * Price::OUTPUT
        + cache_read as f64 * Price::CACHE_READ
        + cache_creation as f64 * Price::CACHE_WRITE)
        / 1_000_000.0;
    (c * 100.0).round() / 100.0
}

/// Per-model API pay-as-you-go rates, USD per 1M tokens (#72/#73). Matched by
/// family prefix; null/unknown falls back to Opus. Cache read = 10% of input,
/// cache write = 125% of input.
struct ModelPrice {
    input: f64,
    output: f64,
    cache_read: f64,
    cache_write: f64,
}

fn price_for(model: Option<&str>) -> ModelPrice {
    let m = model.unwrap_or("").to_ascii_lowercase();
    let (input, output) = if m.contains("haiku") {
        (1.0, 5.0)
    } else if m.contains("sonnet") {
        (3.0, 15.0)
    } else if m.contains("fable") || m.contains("mythos") {
        (10.0, 50.0)
    } else {
        (5.0, 25.0) // opus / unknown fallback
    };
    ModelPrice {
        input,
        output,
        cache_read: input * 0.10,
        cache_write: input * 1.25,
    }
}

/// API-equivalent cost for one model's token totals (not rounded — sum first).
fn cost_for(
    model: Option<&str>,
    input: i64,
    output: i64,
    cache_read: i64,
    cache_creation: i64,
) -> f64 {
    let p = price_for(model);
    (input as f64 * p.input
        + output as f64 * p.output
        + cache_read as f64 * p.cache_read
        + cache_creation as f64 * p.cache_write)
        / 1_000_000.0
}

#[derive(Deserialize)]
struct ReposQuery {
    /// Time window: `24h`, `7d`, `30d`, or `all`. Defaults to `30d`.
    since: Option<String>,
    /// Max repos returned (1..=500, default 100).
    limit: Option<i64>,
    /// Viewer IANA timezone (e.g. `Europe/Berlin`) for series bucketing.
    /// Optional; invalid/missing falls back to UTC (see `safe_tz`).
    tz: Option<String>,
}

#[derive(sqlx::FromRow)]
struct RepoRow {
    repo: String,
    sessions: i64,
    input_tokens: i64,
    output_tokens: i64,
    cache_read_tokens: i64,
    cache_creation_tokens: i64,
    hook_overhead_tokens: i64,
    last_active: DateTime<Utc>,
}

#[derive(Serialize)]
struct RepoOut {
    repo: String,
    sessions: i64,
    input_tokens: i64,
    output_tokens: i64,
    cache_read_tokens: i64,
    cache_creation_tokens: i64,
    hook_overhead_tokens: i64,
    total_tokens: i64,
    estimated_cost_usd: f64,
    last_active: DateTime<Utc>,
}

#[derive(Serialize)]
struct ReposResponse {
    since: String,
    repos: Vec<RepoOut>,
}

async fn list_repos(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<ReposQuery>,
) -> Result<Json<ReposResponse>, (StatusCode, String)> {
    let (user_id, _) = auth_supabase_user(&st, &headers).await?;

    let since_label = q.since.unwrap_or_else(|| "30d".to_string());
    let cutoff = parse_since(&since_label).ok_or((
        StatusCode::BAD_REQUEST,
        "invalid `since` (use 24h|7d|30d|all)".to_string(),
    ))?;
    let limit = q.limit.unwrap_or(100).clamp(1, 500);

    let rows: Vec<RepoRow> = sqlx::query_as(
        r#"
        select
            coalesce(a.group_name, t.repo)                       as repo,
            count(*)::bigint                                     as sessions,
            coalesce(sum(t.input_tokens), 0)::bigint            as input_tokens,
            coalesce(sum(t.output_tokens), 0)::bigint           as output_tokens,
            coalesce(sum(t.cache_read_input_tokens), 0)::bigint as cache_read_tokens,
            coalesce(sum(t.cache_creation_input_tokens), 0)::bigint as cache_creation_tokens,
            coalesce(sum(t.hook_overhead_tokens), 0)::bigint    as hook_overhead_tokens,
            max(t.ended_at)                                     as last_active
        from token_logs t
        left join repo_aliases a
               on a.user_id = t.user_id and a.repo = t.repo
        where t.user_id = $1
          and ($2::timestamptz is null or t.ended_at >= $2)
        group by coalesce(a.group_name, t.repo)
        order by max(t.ended_at) desc
        limit $3
        "#,
    )
    .bind(user_id)
    .bind(cutoff)
    .bind(limit)
    .fetch_all(&st.db)
    .await
    .map_err(internal)?;

    let repos = rows
        .into_iter()
        .map(|r| RepoOut {
            total_tokens: r.input_tokens + r.output_tokens + r.cache_creation_tokens,
            estimated_cost_usd: cost_usd(
                r.input_tokens,
                r.output_tokens,
                r.cache_read_tokens,
                r.cache_creation_tokens,
            ),
            repo: r.repo,
            sessions: r.sessions,
            input_tokens: r.input_tokens,
            output_tokens: r.output_tokens,
            cache_read_tokens: r.cache_read_tokens,
            cache_creation_tokens: r.cache_creation_tokens,
            hook_overhead_tokens: r.hook_overhead_tokens,
            last_active: r.last_active,
        })
        .collect();

    Ok(Json(ReposResponse {
        since: since_label,
        repos,
    }))
}

/// Resolve a `since` label to an optional cutoff timestamp. `all` → None.
/// Returns None for *invalid* input (caller turns that into 400).
fn parse_since(label: &str) -> Option<Option<DateTime<Utc>>> {
    if label == "all" {
        return Some(None);
    }
    let (num, unit) = label.split_at(label.len().saturating_sub(1));
    let n: i64 = num.parse().ok()?;
    if n < 0 {
        return None;
    }
    let dur = match unit {
        "h" => Duration::hours(n),
        "d" => Duration::days(n),
        _ => return None,
    };
    Some(Some(Utc::now() - dur))
}

// Window length for period-over-period comparison; None for "all"/invalid.
fn parse_window_duration(label: &str) -> Option<Duration> {
    if label == "all" {
        return None;
    }
    let (num, unit) = label.split_at(label.len().saturating_sub(1));
    let n: i64 = num.parse().ok()?;
    if n <= 0 {
        return None;
    }
    match unit {
        "h" => Some(Duration::hours(n)),
        "d" => Some(Duration::days(n)),
        _ => None,
    }
}

fn determine_grouping_unit(since: &str) -> &'static str {
    match since {
        "1h" => "minute",
        "5h" => "minute",
        "12h" => "hour",
        "24h" => "hour",
        _ => "day",
    }
}

/// Validate a client-supplied IANA timezone (e.g. "Europe/Berlin"). Returns the
/// name unchanged if it is a real zone, otherwise "UTC". This is bound as a query
/// parameter (so it is injection-safe regardless), but validating here means an
/// unknown name falls back gracefully instead of erroring the `AT TIME ZONE`
/// expression at query time. Charts bucket by local calendar day/hour in this zone.
fn safe_tz(tz: &Option<String>) -> String {
    match tz {
        Some(s) if s.parse::<chrono_tz::Tz>().is_ok() => s.clone(),
        _ => "UTC".to_string(),
    }
}

// ---- GET /v1/repos/:name/series : daily time-series for one repo -----------

#[derive(sqlx::FromRow)]
struct SeriesRow {
    day: DateTime<Utc>,
    sessions: i64,
    input_tokens: i64,
    output_tokens: i64,
    cache_read_tokens: i64,
    cache_creation_tokens: i64,
}

#[derive(Serialize)]
struct SeriesPoint {
    day: DateTime<Utc>,
    sessions: i64,
    input_tokens: i64,
    output_tokens: i64,
    cache_read_tokens: i64,
    cache_creation_tokens: i64,
    total_tokens: i64,
    estimated_cost_usd: f64,
}

#[derive(Serialize)]
struct SeriesResponse {
    repo: String,
    since: String,
    points: Vec<SeriesPoint>,
}

async fn repo_series(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(name): Path<String>,
    Query(q): Query<ReposQuery>,
) -> Result<Json<SeriesResponse>, (StatusCode, String)> {
    let (user_id, _) = auth_supabase_user(&st, &headers).await?;

    let since_label = q.since.unwrap_or_else(|| "30d".to_string());
    let cutoff = parse_since(&since_label).ok_or((
        StatusCode::BAD_REQUEST,
        "invalid `since` (use 24h|7d|30d|all)".to_string(),
    ))?;
    let unit = determine_grouping_unit(&since_label);
    let tz = safe_tz(&q.tz);

    let rows: Vec<SeriesRow> = sqlx::query_as(
        r#"
        select
            date_trunc($4, t.ended_at at time zone $5) at time zone $5 as day,
            count(*)::bigint                                   as sessions,
            coalesce(sum(t.input_tokens), 0)::bigint           as input_tokens,
            coalesce(sum(t.output_tokens), 0)::bigint          as output_tokens,
            coalesce(sum(t.cache_read_input_tokens), 0)::bigint as cache_read_tokens,
            coalesce(sum(t.cache_creation_input_tokens), 0)::bigint as cache_creation_tokens
        from token_logs t
        left join repo_aliases a
               on a.user_id = t.user_id and a.repo = t.repo
        where t.user_id = $1
          -- a group name folds its members; any other raw repo name (aliased
          -- or not) drills down to that repo's own rows (session pages link
          -- raw names). Never both: a name that IS a group must not also pull
          -- in a same-named raw repo that sits in another group.
          and (coalesce(a.group_name, t.repo) = $2
               or (t.repo = $2 and not exists (
                   select 1 from repo_aliases g where g.user_id = $1 and g.group_name = $2)))
          and ($3::timestamptz is null or t.ended_at >= $3)
        group by day
        order by day asc
        "#,
    )
    .bind(user_id)
    .bind(&name)
    .bind(cutoff)
    .bind(unit)
    .bind(&tz)
    .fetch_all(&st.db)
    .await
    .map_err(internal)?;

    let points = rows
        .into_iter()
        .map(|r| SeriesPoint {
            total_tokens: r.input_tokens + r.output_tokens + r.cache_creation_tokens,
            estimated_cost_usd: cost_usd(
                r.input_tokens,
                r.output_tokens,
                r.cache_read_tokens,
                r.cache_creation_tokens,
            ),
            day: r.day,
            sessions: r.sessions,
            input_tokens: r.input_tokens,
            output_tokens: r.output_tokens,
            cache_read_tokens: r.cache_read_tokens,
            cache_creation_tokens: r.cache_creation_tokens,
        })
        .collect();

    Ok(Json(SeriesResponse {
        repo: name,
        since: since_label,
        points,
    }))
}

// ---- /v1/repo-groups : manual repo → group mapping (#224) ------------------
// Raw token_logs.repo is never mutated; a group is purely an alias layer applied
// at query time. Both the web dashboard (JWT) and the `tokenmoth` CLI (api key)
// drive these — see `auth_any`.

#[derive(sqlx::FromRow)]
struct AliasRow {
    repo: String,
    group_name: String,
}

#[derive(Serialize)]
struct RepoGroupOut {
    group: String,
    members: Vec<String>,
}

/// `GET /v1/repo-groups` — every alias the caller has, folded by group name.
async fn list_repo_groups(
    State(st): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<RepoGroupOut>>, (StatusCode, String)> {
    let user_id = auth_any(&st, &headers).await?;
    let rows: Vec<AliasRow> = sqlx::query_as(
        "select repo, group_name from repo_aliases where user_id = $1 order by group_name, repo",
    )
    .bind(user_id)
    .fetch_all(&st.db)
    .await
    .map_err(internal)?;

    let mut groups: Vec<RepoGroupOut> = Vec::new();
    for r in rows {
        match groups.last_mut() {
            Some(g) if g.group == r.group_name => g.members.push(r.repo),
            _ => groups.push(RepoGroupOut {
                group: r.group_name,
                members: vec![r.repo],
            }),
        }
    }
    Ok(Json(groups))
}

#[derive(Deserialize)]
struct CreateGroupBody {
    group: String,
    repos: Vec<String>,
}

/// `POST /v1/repo-groups` — merge `repos` into `group`. Idempotent: re-merging the
/// same set is a no-op (upsert on the (user_id, repo) primary key). A repo that
/// already sits in another group is MOVED to `group` (a repo has at most one
/// group): this is how `tokenmoth group add` regroups. The dashboard can't do it
/// by accident, because a folded repo isn't a pickable row there.
async fn create_repo_group(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<CreateGroupBody>,
) -> Result<StatusCode, (StatusCode, String)> {
    let user_id = auth_any(&st, &headers).await?;
    let group = body.group.trim().to_string();
    if let Err(msg) = check_group_name(&group, "group name") {
        return Err((StatusCode::BAD_REQUEST, msg));
    }
    if body.repos.len() > MAX_GROUP_REPOS {
        return Err((
            StatusCode::BAD_REQUEST,
            format!("at most {MAX_GROUP_REPOS} repos per request"),
        ));
    }
    // Trim, dedupe, and skip a self-map (repo == group): a repo named like its
    // group already folds into it via coalesce(group_name, repo).
    let mut repos: Vec<String> = Vec::new();
    for raw in body.repos {
        let r = raw.trim().to_string();
        if r.is_empty() || r == group || repos.contains(&r) {
            continue;
        }
        if let Err(msg) = check_name(&r, "repo name", MAX_REPO_NAME_CHARS) {
            return Err((StatusCode::BAD_REQUEST, msg));
        }
        repos.push(r);
    }
    if repos.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            "at least one repo is required".to_string(),
        ));
    }

    // Checks + upsert run in one transaction under a per-user lock, so two
    // concurrent merges (dashboard + CLI) can't each pass the chain checks and
    // together build a 2-level chain.
    let mut tx = st.db.begin().await.map_err(internal)?;
    sqlx::query("select pg_advisory_xact_lock(hashtext('repo_aliases:' || $1::text))")
        .bind(user_id)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;

    // Guard against a 2-level chain: a repo that is itself an existing group name
    // would orphan that group's members. Reject rather than silently flatten.
    let clash: Option<String> = sqlx::query_scalar(
        "select group_name from repo_aliases
          where user_id = $1 and group_name = any($2) limit 1",
    )
    .bind(user_id)
    .bind(&repos)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    if let Some(c) = clash {
        return Err((
            StatusCode::CONFLICT,
            format!("`{c}` is already a group name; remove that group first"),
        ));
    }
    // ...and the reverse: naming the group after a repo that already sits in a
    // DIFFERENT group would show that repo's rows under one name and the new
    // group's under the same name, split. Move it out of its group first.
    let taken: Option<String> = sqlx::query_scalar(
        "select group_name from repo_aliases
          where user_id = $1 and repo = $2 and group_name <> $2 limit 1",
    )
    .bind(user_id)
    .bind(&group)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    if let Some(other) = taken {
        return Err((
            StatusCode::CONFLICT,
            format!("`{group}` is a member of group `{other}`; remove it from that group first"),
        ));
    }

    sqlx::query(
        "insert into repo_aliases (user_id, repo, group_name)
         select $1, unnest($2::text[]), $3
         on conflict (user_id, repo) do update set group_name = excluded.group_name",
    )
    .bind(user_id)
    .bind(&repos)
    .bind(&group)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;

    tx.commit().await.map_err(internal)?;

    Ok(StatusCode::NO_CONTENT)
}

/// Upper bound on repos merged in one request (a page of the dashboard list).
const MAX_GROUP_REPOS: usize = 100;

/// Group names are display labels and URL path segments.
const MAX_GROUP_NAME_CHARS: usize = 100;
/// Member names are git basenames from ingest, which caps nothing itself, so
/// the cap is the filesystem's own per-name limit (NAME_MAX = 255): every repo
/// ingest can produce stays groupable, while one request can't store
/// arbitrarily long strings.
const MAX_REPO_NAME_CHARS: usize = 255;

fn check_group_name(name: &str, what: &str) -> Result<(), String> {
    check_name(name, what, MAX_GROUP_NAME_CHARS)
}

/// Non-empty, at most `max` chars, no control chars, and not path-like or a
/// drive/fs root (same rule as ingested repo names, `is_repo_rootish`). The
/// message never echoes the rejected value.
fn check_name(name: &str, what: &str, max: usize) -> Result<(), String> {
    if name.is_empty() {
        return Err(format!("{what} is required"));
    }
    if name.chars().count() > max {
        return Err(format!("{what} is too long (max {max} characters)"));
    }
    if name.chars().any(char::is_control) || is_repo_rootish(name) || hides_username(name) {
        return Err(format!(
            "{what} is not valid (no slashes, control characters or drive roots)"
        ));
    }
    Ok(())
}

/// `DELETE /v1/repo-groups/:group` — unmerge: drop every alias for the group so
/// its members split back to their raw names. With `?member=<repo>`, pull just one
/// repo out of the group.
#[derive(Deserialize)]
struct DeleteGroupQuery {
    member: Option<String>,
}

async fn delete_repo_group(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(group): Path<String>,
    Query(q): Query<DeleteGroupQuery>,
) -> Result<StatusCode, (StatusCode, String)> {
    let user_id = auth_any(&st, &headers).await?;
    let group = group.trim().to_string();
    let affected = match q
        .member
        .map(|m| m.trim().to_string())
        .filter(|m| !m.is_empty())
    {
        Some(member) => {
            sqlx::query(
                "delete from repo_aliases where user_id = $1 and group_name = $2 and repo = $3",
            )
            .bind(user_id)
            .bind(&group)
            .bind(&member)
            .execute(&st.db)
            .await
        }
        None => {
            sqlx::query("delete from repo_aliases where user_id = $1 and group_name = $2")
                .bind(user_id)
                .bind(&group)
                .execute(&st.db)
                .await
        }
    }
    .map_err(internal)?;

    if affected.rows_affected() == 0 {
        return Err((StatusCode::NOT_FOUND, "no such group".to_string()));
    }
    Ok(StatusCode::NO_CONTENT)
}

// ---- GET /v1/repo-groups/suggestions : likely groups (#230) -----------------
// Read-only. Accepting a suggestion is a normal POST /v1/repo-groups with its
// `proposed_group` and `members`; nothing here writes.

#[derive(sqlx::FromRow)]
struct RepoCountRow {
    repo: String,
    sessions: i64,
}

#[derive(Serialize, Debug, PartialEq)]
struct GroupSuggestion {
    /// The most used spelling, or the name of the existing group to extend.
    proposed_group: String,
    /// Ungrouped raw repos. Holds `proposed_group` itself unless that is an
    /// existing group.
    members: Vec<String>,
    reason: &'static str,
}

const REASON_SAME_NAME: &str = "same name apart from upper/lower case and separators";

/// Comparison key: lowercase, without `-`, `_`, `.` and spaces. A separator
/// between two digits stays (as `-`), so `app-1-2` and `app-12` differ.
fn repo_name_key(name: &str) -> String {
    let mut key = String::new();
    let mut separated = false;
    for c in name.chars() {
        if matches!(c, '-' | '_' | '.') || c.is_whitespace() {
            separated = true;
            continue;
        }
        if separated && c.is_numeric() && key.ends_with(char::is_numeric) {
            key.push('-');
        }
        separated = false;
        key.extend(c.to_lowercase());
    }
    key
}

/// Cluster ungrouped repos whose names share a key. `unknown` and grouped repos
/// (members, or a repo named like a group) are never suggested. A cluster that
/// matches one existing group extends it; one that matches several is dropped,
/// because the right target is not clear.
fn suggest_groups(repos: Vec<RepoCountRow>, aliases: &[AliasRow]) -> Vec<GroupSuggestion> {
    use std::collections::{BTreeMap, BTreeSet, HashSet};

    let mut grouped: HashSet<&str> = HashSet::new();
    let mut groups_by_key: BTreeMap<String, BTreeSet<&str>> = BTreeMap::new();
    for a in aliases {
        for name in [&a.repo, &a.group_name] {
            grouped.insert(name);
            groups_by_key
                .entry(repo_name_key(name))
                .or_default()
                .insert(&a.group_name);
        }
    }

    let mut clusters: BTreeMap<String, Vec<RepoCountRow>> = BTreeMap::new();
    for r in repos {
        let key = repo_name_key(&r.repo);
        // Any member may become the group name, so it has to pass as one.
        if key.is_empty()
            || key == "unknown"
            || grouped.contains(r.repo.as_str())
            || r.repo.trim() != r.repo
            || check_group_name(&r.repo, "repo name").is_err()
        {
            continue;
        }
        clusters.entry(key).or_default().push(r);
    }

    let mut out = Vec::new();
    for (key, mut cluster) in clusters {
        cluster.sort_by(|a, b| b.sessions.cmp(&a.sessions).then(a.repo.cmp(&b.repo)));
        let proposed_group = match groups_by_key.get(&key) {
            Some(g) if g.len() > 1 => continue,
            Some(g) => g.iter().next().unwrap_or(&"").to_string(),
            None if cluster.len() < 2 => continue,
            None => cluster[0].repo.clone(),
        };
        cluster.truncate(MAX_GROUP_REPOS);
        out.push(GroupSuggestion {
            proposed_group,
            members: cluster.into_iter().map(|r| r.repo).collect(),
            reason: REASON_SAME_NAME,
        });
    }
    out
}

/// `GET /v1/repo-groups/suggestions` — over the caller's whole history, so a
/// suggestion does not come and go with the dashboard's time window.
async fn suggest_repo_groups(
    State(st): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<GroupSuggestion>>, (StatusCode, String)> {
    let user_id = auth_any(&st, &headers).await?;
    let repos: Vec<RepoCountRow> = sqlx::query_as(
        "select repo, count(*)::bigint as sessions from token_logs where user_id = $1 group by repo",
    )
    .bind(user_id)
    .fetch_all(&st.db)
    .await
    .map_err(internal)?;
    let aliases: Vec<AliasRow> =
        sqlx::query_as("select repo, group_name from repo_aliases where user_id = $1")
            .bind(user_id)
            .fetch_all(&st.db)
            .await
            .map_err(internal)?;
    Ok(Json(suggest_groups(repos, &aliases)))
}

// ---- GET /v1/series : account-wide daily series (all repos) ----------------

#[derive(Serialize)]
struct AccountSeriesResponse {
    since: String,
    points: Vec<SeriesPoint>,
}

async fn account_series(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<ReposQuery>,
) -> Result<Json<AccountSeriesResponse>, (StatusCode, String)> {
    let (user_id, _) = auth_supabase_user(&st, &headers).await?;

    let since_label = q.since.unwrap_or_else(|| "30d".to_string());
    let cutoff = parse_since(&since_label).ok_or((
        StatusCode::BAD_REQUEST,
        "invalid `since` (use 24h|7d|30d|all)".to_string(),
    ))?;
    let unit = determine_grouping_unit(&since_label);
    let tz = safe_tz(&q.tz);

    let rows: Vec<SeriesRow> = sqlx::query_as(
        r#"
        select
            date_trunc($3, ended_at at time zone $4) at time zone $4 as day,
            count(*)::bigint                                   as sessions,
            coalesce(sum(input_tokens), 0)::bigint             as input_tokens,
            coalesce(sum(output_tokens), 0)::bigint            as output_tokens,
            coalesce(sum(cache_read_input_tokens), 0)::bigint  as cache_read_tokens,
            coalesce(sum(cache_creation_input_tokens), 0)::bigint as cache_creation_tokens
        from token_logs
        where user_id = $1
          and ($2::timestamptz is null or ended_at >= $2)
        group by day
        order by day asc
        "#,
    )
    .bind(user_id)
    .bind(cutoff)
    .bind(unit)
    .bind(&tz)
    .fetch_all(&st.db)
    .await
    .map_err(internal)?;

    let points = rows
        .into_iter()
        .map(|r| SeriesPoint {
            total_tokens: r.input_tokens + r.output_tokens + r.cache_creation_tokens,
            estimated_cost_usd: cost_usd(
                r.input_tokens,
                r.output_tokens,
                r.cache_read_tokens,
                r.cache_creation_tokens,
            ),
            day: r.day,
            sessions: r.sessions,
            input_tokens: r.input_tokens,
            output_tokens: r.output_tokens,
            cache_read_tokens: r.cache_read_tokens,
            cache_creation_tokens: r.cache_creation_tokens,
        })
        .collect();

    Ok(Json(AccountSeriesResponse {
        since: since_label,
        points,
    }))
}

// ---- key management (admin-gated) -----------------------------------------

#[derive(Serialize)]
struct KeyOut {
    id: uuid::Uuid,
    masked: String,
    label: Option<String>,
    created_at: DateTime<Utc>,
    revoked_at: Option<DateTime<Utc>>,
    active: bool,
}

#[derive(sqlx::FromRow)]
struct KeyRow {
    id: uuid::Uuid,
    key_prefix: String,
    label: Option<String>,
    created_at: DateTime<Utc>,
    revoked_at: Option<DateTime<Utc>>,
}

#[derive(Deserialize)]
struct CreateKeyReq {
    #[serde(default)]
    label: Option<String>,
}

#[derive(Serialize)]
struct CreatedKey {
    id: uuid::Uuid,
    key: String, // full secret — shown ONCE
    label: Option<String>,
}

/// Show only the shape of a key from its stored prefix: `tm_ab12…`.
/// The full secret is never stored, so the mask is prefix-only (audit:
/// plaintext key storage).
fn mask_key(prefix: &str) -> String {
    let body = prefix.strip_prefix("tm_").unwrap_or(prefix);
    if body.len() < 4 {
        return "tm_…".to_string();
    }
    format!("tm_{}…", &body[..4])
}

async fn list_keys(
    State(st): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<KeyOut>>, (StatusCode, String)> {
    let (user_id, _) = auth_supabase_user(&st, &headers).await?;
    let rows: Vec<KeyRow> = sqlx::query_as(
        "select id, key_prefix, label, created_at, revoked_at from api_keys
         where user_id = $1 order by created_at desc",
    )
    .bind(user_id)
    .fetch_all(&st.db)
    .await
    .map_err(internal)?;

    let out = rows
        .into_iter()
        .map(|r| KeyOut {
            masked: mask_key(&r.key_prefix),
            active: r.revoked_at.is_none(),
            id: r.id,
            label: r.label,
            created_at: r.created_at,
            revoked_at: r.revoked_at,
        })
        .collect();
    Ok(Json(out))
}

async fn create_key(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<CreateKeyReq>,
) -> Result<(StatusCode, Json<CreatedKey>), (StatusCode, String)> {
    let (user_id, _) = auth_supabase_user(&st, &headers).await?;

    // Typed by the user: kept as it is ("work / laptop"), unless it is an
    // absolute path (#349).
    let label = req.label.map(|l| {
        if is_absolute_path(&l) {
            clean_repo(&l)
        } else {
            l
        }
    });

    // Full secret is returned ONCE; only its hash + display prefix are stored.
    let key = format!("tm_{}", uuid::Uuid::new_v4().simple());
    let id: uuid::Uuid = sqlx::query_scalar(
        "insert into api_keys (key_hash, key_prefix, user_id, label)
         values ($1, $2, $3, $4) returning id",
    )
    .bind(hash_key(&key))
    .bind(key_prefix(&key))
    .bind(user_id)
    .bind(&label)
    .fetch_one(&st.db)
    .await
    .map_err(internal)?;

    Ok((StatusCode::CREATED, Json(CreatedKey { id, key, label })))
}

async fn revoke_key(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<uuid::Uuid>,
) -> Result<StatusCode, (StatusCode, String)> {
    let (user_id, _) = auth_supabase_user(&st, &headers).await?;
    let res = sqlx::query(
        "update api_keys set revoked_at = now() where id = $1 and user_id = $2 and revoked_at is null",
    )
    .bind(id)
    .bind(user_id)
    .execute(&st.db)
    .await
    .map_err(internal)?;
    if res.rows_affected() == 0 {
        return Err((
            StatusCode::NOT_FOUND,
            "no active key with that id".to_string(),
        ));
    }
    Ok(StatusCode::NO_CONTENT)
}

// ---- GET /v1/models : per-model rollup (#27) -------------------------------

/// Per-model token rollup over a window. Binds $1 = user_id, $2 = cutoff.
/// Reads the real per-model split from `model_usage` (#model-breakdown); rows
/// from a CLI that predates it (model_usage '{}') fall back to the session-level
/// `model` column so historical data isn't dropped. Shared by /v1/models and
/// the dashboard so the two never diverge.
const MODEL_ROLLUP_SQL: &str = r#"
        with per_model as (
            select e.key                        as model,
                   (e.value->>0)::bigint        as input_tokens,
                   (e.value->>1)::bigint        as cache_read_tokens,
                   (e.value->>2)::bigint        as cache_creation_tokens,
                   (e.value->>3)::bigint        as output_tokens,
                   session_id
            from token_logs
                 cross join lateral jsonb_each(model_usage) as e
            where user_id = $1 and ($2::timestamptz is null or ended_at >= $2)
                  and model_usage <> '{}'::jsonb
            union all
            select coalesce(nullif(model, ''), 'unknown'),
                   input_tokens, cache_read_input_tokens, cache_creation_input_tokens,
                   output_tokens, session_id
            from token_logs
            where user_id = $1 and ($2::timestamptz is null or ended_at >= $2)
                  and model_usage = '{}'::jsonb
        )
        select model,
               count(distinct session_id)::bigint              as sessions,
               coalesce(sum(input_tokens), 0)::bigint          as input_tokens,
               coalesce(sum(output_tokens), 0)::bigint         as output_tokens,
               coalesce(sum(cache_read_tokens), 0)::bigint     as cache_read_tokens,
               coalesce(sum(cache_creation_tokens), 0)::bigint as cache_creation_tokens
        from per_model
        group by model
        order by (coalesce(sum(input_tokens),0) + coalesce(sum(output_tokens),0)
                + coalesce(sum(cache_creation_tokens),0)) desc
"#;

#[derive(sqlx::FromRow)]
struct ModelRow {
    model: String,
    sessions: i64,
    input_tokens: i64,
    output_tokens: i64,
    cache_read_tokens: i64,
    cache_creation_tokens: i64,
}

#[derive(Serialize)]
struct ModelOut {
    model: String,
    sessions: i64,
    total_tokens: i64,
    input_tokens: i64,
    output_tokens: i64,
    cache_read_tokens: i64,
    cache_creation_tokens: i64,
}

async fn list_models(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<ReposQuery>,
) -> Result<Json<Vec<ModelOut>>, (StatusCode, String)> {
    let (user_id, _) = auth_supabase_user(&st, &headers).await?;
    let since = q.since.unwrap_or_else(|| "30d".to_string());
    let cutoff =
        parse_since(&since).ok_or((StatusCode::BAD_REQUEST, "invalid `since`".to_string()))?;

    let rows: Vec<ModelRow> = sqlx::query_as(MODEL_ROLLUP_SQL)
        .bind(user_id)
        .bind(cutoff)
        .fetch_all(&st.db)
        .await
        .map_err(internal)?;

    let out = rows
        .into_iter()
        .map(|r| ModelOut {
            total_tokens: r.input_tokens + r.output_tokens + r.cache_creation_tokens,
            model: r.model,
            sessions: r.sessions,
            input_tokens: r.input_tokens,
            output_tokens: r.output_tokens,
            cache_read_tokens: r.cache_read_tokens,
            cache_creation_tokens: r.cache_creation_tokens,
        })
        .collect();
    Ok(Json(out))
}

// ---- GET /v1/trends : period-over-period + projection (#28) -----------------

#[derive(sqlx::FromRow)]
struct TrendRow {
    current_tokens: i64,
    previous_tokens: i64,
    current_sessions: i64,
    previous_sessions: i64,
}

#[derive(Serialize)]
struct TrendsOut {
    since: String,
    current_tokens: i64,
    previous_tokens: i64,
    has_previous: bool,
    delta_pct: Option<f64>,
    current_sessions: i64,
    previous_sessions: i64,
    daily_avg_tokens: i64,
    projected_monthly_tokens: i64,
}

async fn trends(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<ReposQuery>,
) -> Result<Json<TrendsOut>, (StatusCode, String)> {
    let (user_id, _) = auth_supabase_user(&st, &headers).await?;
    let since = q.since.unwrap_or_else(|| "30d".to_string());
    let dur = parse_window_duration(&since);
    let now = Utc::now();
    let epoch = DateTime::<Utc>::from_timestamp(0, 0).unwrap();
    let cur_start = dur.map(|d| now - d).unwrap_or(epoch);
    let prev_start = dur.map(|d| now - d * 2).unwrap_or(epoch);
    let has_previous = dur.is_some();

    let row: TrendRow = sqlx::query_as(
        r#"
        with t as (
            select ended_at,
                   (input_tokens + output_tokens + cache_creation_input_tokens) as tok
            -- $3 (previous-window start; epoch for `all`) bounds the scan so we
            -- never read history older than the comparison window (audit).
            from token_logs where user_id = $1 and ended_at >= $3
        )
        select
          coalesce(sum(case when ended_at >= $2 then tok else 0 end), 0)::bigint                       as current_tokens,
          coalesce(sum(case when ended_at >= $3 and ended_at < $2 then tok else 0 end), 0)::bigint      as previous_tokens,
          count(*) filter (where ended_at >= $2)::bigint                                                as current_sessions,
          count(*) filter (where ended_at >= $3 and ended_at < $2)::bigint                              as previous_sessions
        from t
        "#,
    )
    .bind(user_id)
    .bind(cur_start)
    .bind(prev_start)
    .fetch_one(&st.db)
    .await
    .map_err(internal)?;

    let delta_pct = if has_previous && row.previous_tokens > 0 {
        Some(
            ((row.current_tokens - row.previous_tokens) as f64 / row.previous_tokens as f64
                * 100.0
                * 10.0)
                .round()
                / 10.0,
        )
    } else {
        None
    };
    let days = dur.map(|d| d.num_days().max(1)).unwrap_or(30);
    let daily_avg = row.current_tokens / days;
    Ok(Json(TrendsOut {
        since,
        current_tokens: row.current_tokens,
        previous_tokens: row.previous_tokens,
        has_previous,
        delta_pct,
        current_sessions: row.current_sessions,
        previous_sessions: row.previous_sessions,
        daily_avg_tokens: daily_avg,
        projected_monthly_tokens: daily_avg * 30,
    }))
}

// ---- GET /v1/dashboard : repos + series + models + trends in ONE response --
// (#65) Collapses the dashboard's 4 parallel calls into one request → one DB
// connection (queries run sequentially on st.db), so it stays
// well under the Supabase session-pooler 15-client cap.

#[derive(sqlx::FromRow, Serialize)]
struct HookOverheadOut {
    hook: String,
    tokens: i64,
    sessions: i64,
}

/// Loaded-vs-called rollup per MCP server (#153). Only counts sessions ingested
/// by a call-tracking CLI (turn_count > 0) — older rows can't distinguish
/// "never called" from "not measured".
#[derive(sqlx::FromRow, Serialize)]
struct McpUsageOut {
    server: String,
    sessions_loaded: i64,
    sessions_called: i64,
    calls: i64,
}

#[derive(Serialize)]
struct DashboardResponse {
    since: String,
    repos: Vec<RepoOut>,
    series: Vec<SeriesPoint>,
    models: Vec<ModelOut>,
    trends: TrendsOut,
    /// API pay-as-you-go cost of this window's usage, priced per model (#72).
    api_cost_usd: f64,
    /// Total overhead tokens per hook/plugin across the window, ranked (#85).
    overhead_by_hook: Vec<HookOverheadOut>,
    /// Loaded-vs-called per MCP server across the window (#153).
    mcp_usage: Vec<McpUsageOut>,
    /// Avg measured first-call context across call-tracking sessions (#152).
    avg_baseline_tokens: i64,
}

async fn dashboard(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<ReposQuery>,
) -> Result<Json<DashboardResponse>, (StatusCode, String)> {
    let (user_id, _) = auth_supabase_user(&st, &headers).await?;
    let since = q.since.unwrap_or_else(|| "30d".to_string());
    let cutoff = parse_since(&since).ok_or((
        StatusCode::BAD_REQUEST,
        "invalid `since` (use 24h|7d|30d|90d|all)".to_string(),
    ))?;

    // The seven blocks below are independent reads over (user_id, cutoff); run
    // them concurrently via try_join! so wall time is bounded by the slowest
    // query, not the sum (#audit perf). With TOKENMOTH_DB_MAX_CONN=1 they
    // serialize on the pool exactly as before — strictly no worse.

    // 1) per-repo rollups
    let repo_fut = sqlx::query_as::<_, RepoRow>(
        r#"
        select coalesce(a.group_name, t.repo)                   as repo,
               count(*)::bigint                                   as sessions,
               coalesce(sum(t.input_tokens), 0)::bigint           as input_tokens,
               coalesce(sum(t.output_tokens), 0)::bigint          as output_tokens,
               coalesce(sum(t.cache_read_input_tokens), 0)::bigint as cache_read_tokens,
               coalesce(sum(t.cache_creation_input_tokens), 0)::bigint as cache_creation_tokens,
               coalesce(sum(t.hook_overhead_tokens), 0)::bigint   as hook_overhead_tokens,
               max(t.ended_at)                                    as last_active
        from token_logs t
        left join repo_aliases a
               on a.user_id = t.user_id and a.repo = t.repo
        where t.user_id = $1 and ($2::timestamptz is null or t.ended_at >= $2)
        group by coalesce(a.group_name, t.repo) order by max(t.ended_at) desc limit 500
        "#,
    )
    .bind(user_id)
    .bind(cutoff)
    .fetch_all(&st.db);

    // 2) account-wide daily series
    let unit = determine_grouping_unit(&since);
    let tz = safe_tz(&q.tz);
    let series_fut = sqlx::query_as::<_, SeriesRow>(
        r#"
        select date_trunc($3, ended_at at time zone $4) at time zone $4 as day,
               count(*)::bigint                                   as sessions,
               coalesce(sum(input_tokens), 0)::bigint             as input_tokens,
               coalesce(sum(output_tokens), 0)::bigint            as output_tokens,
               coalesce(sum(cache_read_input_tokens), 0)::bigint  as cache_read_tokens,
               coalesce(sum(cache_creation_input_tokens), 0)::bigint as cache_creation_tokens
        from token_logs
        where user_id = $1 and ($2::timestamptz is null or ended_at >= $2)
        group by day order by day asc
        "#,
    )
    .bind(user_id)
    .bind(cutoff)
    .bind(unit)
    .bind(&tz)
    .fetch_all(&st.db);

    // 3) per-model rollups
    let model_fut = sqlx::query_as::<_, ModelRow>(MODEL_ROLLUP_SQL)
        .bind(user_id)
        .bind(cutoff)
        .fetch_all(&st.db);

    // 4) trends (period-over-period + projection)
    let dur = parse_window_duration(&since);
    let now = Utc::now();
    let epoch = DateTime::<Utc>::from_timestamp(0, 0).unwrap();
    let cur_start = dur.map(|d| now - d).unwrap_or(epoch);
    let prev_start = dur.map(|d| now - d * 2).unwrap_or(epoch);
    let has_previous = dur.is_some();
    let trend_fut = sqlx::query_as::<_, TrendRow>(
        r#"
        with t as (
            select ended_at, (input_tokens + output_tokens + cache_creation_input_tokens) as tok
            -- $3 (previous-window start; epoch for `all`) bounds the scan (audit).
            from token_logs where user_id = $1 and ended_at >= $3
        )
        select
          coalesce(sum(case when ended_at >= $2 then tok else 0 end), 0)::bigint                  as current_tokens,
          coalesce(sum(case when ended_at >= $3 and ended_at < $2 then tok else 0 end), 0)::bigint as previous_tokens,
          count(*) filter (where ended_at >= $2)::bigint                                           as current_sessions,
          count(*) filter (where ended_at >= $3 and ended_at < $2)::bigint                         as previous_sessions
        from t
        "#,
    )
    .bind(user_id).bind(cur_start).bind(prev_start).fetch_one(&st.db);

    // 5) overhead aggregated per hook/plugin across the window (#85)
    let hook_fut = sqlx::query_as::<_, HookOverheadOut>(
        r#"
        select key as hook,
               coalesce(sum(value::bigint), 0)::bigint as tokens,
               count(distinct session_id)::bigint      as sessions
        from token_logs t, lateral jsonb_each_text(t.hook_overhead_breakdown) e(key, value)
        where t.user_id = $1 and ($2::timestamptz is null or t.ended_at >= $2)
        group by key
        order by tokens desc
        "#,
    )
    .bind(user_id)
    .bind(cutoff)
    .fetch_all(&st.db);

    // 6) MCP servers: loaded vs actually called (#153). Restricted to rows from
    // a call-tracking CLI (turn_count > 0) — see McpUsageOut. The union covers
    // servers that were called but missed by load detection.
    let mcp_fut = sqlx::query_as::<_, McpUsageOut>(
        r#"
        with s as (
            select session_id, mcp_servers, mcp_calls
            from token_logs
            where user_id = $1 and ($2::timestamptz is null or ended_at >= $2)
              and turn_count > 0
        ), names as (
            select session_id, jsonb_array_elements_text(mcp_servers) as server, mcp_calls from s
            union
            select session_id, jsonb_object_keys(mcp_calls) as server, mcp_calls from s
        )
        select server,
               count(distinct session_id)::bigint as sessions_loaded,
               count(distinct session_id) filter
                 (where coalesce((mcp_calls->>server)::bigint, 0) > 0)::bigint as sessions_called,
               coalesce(sum(coalesce((mcp_calls->>server)::bigint, 0)), 0)::bigint as calls
        from names
        group by server
        order by sessions_loaded desc, server
        "#,
    )
    .bind(user_id)
    .bind(cutoff)
    .fetch_all(&st.db);

    // 7) avg measured baseline across call-tracking sessions (#152)
    let baseline_fut = sqlx::query_scalar::<_, i64>(
        r#"
        select coalesce(avg(baseline_tokens), 0)::bigint
        from token_logs
        where user_id = $1 and ($2::timestamptz is null or ended_at >= $2)
          and turn_count > 0 and baseline_tokens > 0
        "#,
    )
    .bind(user_id)
    .bind(cutoff)
    .fetch_one(&st.db);

    let (
        repo_rows,
        series_rows,
        model_rows,
        trow,
        overhead_by_hook,
        mcp_usage,
        avg_baseline_tokens,
    ) = tokio::try_join!(
        repo_fut,
        series_fut,
        model_fut,
        trend_fut,
        hook_fut,
        mcp_fut,
        baseline_fut
    )
    .map_err(internal)?;

    let repos = repo_rows
        .into_iter()
        .map(|r| RepoOut {
            total_tokens: r.input_tokens + r.output_tokens + r.cache_creation_tokens,
            estimated_cost_usd: cost_usd(
                r.input_tokens,
                r.output_tokens,
                r.cache_read_tokens,
                r.cache_creation_tokens,
            ),
            repo: r.repo,
            sessions: r.sessions,
            input_tokens: r.input_tokens,
            output_tokens: r.output_tokens,
            cache_read_tokens: r.cache_read_tokens,
            cache_creation_tokens: r.cache_creation_tokens,
            hook_overhead_tokens: r.hook_overhead_tokens,
            last_active: r.last_active,
        })
        .collect();

    let series = series_rows
        .into_iter()
        .map(|r| SeriesPoint {
            total_tokens: r.input_tokens + r.output_tokens + r.cache_creation_tokens,
            estimated_cost_usd: cost_usd(
                r.input_tokens,
                r.output_tokens,
                r.cache_read_tokens,
                r.cache_creation_tokens,
            ),
            day: r.day,
            sessions: r.sessions,
            input_tokens: r.input_tokens,
            output_tokens: r.output_tokens,
            cache_read_tokens: r.cache_read_tokens,
            cache_creation_tokens: r.cache_creation_tokens,
        })
        .collect();

    // API-equivalent cost, priced per model (#72/#73), summed then rounded to cents.
    let api_cost_raw: f64 = model_rows
        .iter()
        .map(|r| {
            cost_for(
                Some(&r.model),
                r.input_tokens,
                r.output_tokens,
                r.cache_read_tokens,
                r.cache_creation_tokens,
            )
        })
        .sum();
    let api_cost_usd = (api_cost_raw * 100.0).round() / 100.0;
    let models = model_rows
        .into_iter()
        .map(|r| ModelOut {
            total_tokens: r.input_tokens + r.output_tokens + r.cache_creation_tokens,
            model: r.model,
            sessions: r.sessions,
            input_tokens: r.input_tokens,
            output_tokens: r.output_tokens,
            cache_read_tokens: r.cache_read_tokens,
            cache_creation_tokens: r.cache_creation_tokens,
        })
        .collect();

    let delta_pct = if has_previous && trow.previous_tokens > 0 {
        Some(
            ((trow.current_tokens - trow.previous_tokens) as f64 / trow.previous_tokens as f64
                * 1000.0)
                .round()
                / 10.0,
        )
    } else {
        None
    };
    let days = dur.map(|d| d.num_days().max(1)).unwrap_or(30);
    let daily_avg = trow.current_tokens / days;
    let trends = TrendsOut {
        since: since.clone(),
        current_tokens: trow.current_tokens,
        previous_tokens: trow.previous_tokens,
        has_previous,
        delta_pct,
        current_sessions: trow.current_sessions,
        previous_sessions: trow.previous_sessions,
        daily_avg_tokens: daily_avg,
        projected_monthly_tokens: daily_avg * 30,
    };

    Ok(Json(DashboardResponse {
        since,
        repos,
        series,
        models,
        trends,
        api_cost_usd,
        overhead_by_hook,
        mcp_usage,
        avg_baseline_tokens,
    }))
}

// ---- GET /v1/sessions : recent sessions + per-hook overhead breakdown (#83) -

#[derive(sqlx::FromRow)]
struct SessionRow {
    session_id: String,
    repo: String,
    model: Option<String>,
    input_tokens: i64,
    output_tokens: i64,
    cache_read_tokens: i64,
    cache_creation_tokens: i64,
    hook_overhead_tokens: i64,
    hook_overhead_breakdown: sqlx::types::Json<HashMap<String, i64>>,
    mcp_servers: sqlx::types::Json<Vec<String>>,
    mcp_calls: sqlx::types::Json<HashMap<String, i64>>,
    baseline_tokens: i64,
    turn_count: i64,
    ended_at: DateTime<Utc>,
    source: String,
}

#[derive(Serialize)]
struct SessionOut {
    session_id: String,
    repo: String,
    model: Option<String>,
    total_tokens: i64,
    input_tokens: i64,
    output_tokens: i64,
    cache_read_tokens: i64,
    cache_creation_tokens: i64,
    hook_overhead_tokens: i64,
    hook_overhead_breakdown: HashMap<String, i64>,
    /// MCP server names active for the session's project (#106).
    mcp_servers: Vec<String>,
    /// Tool invocations per MCP server (#153). Empty + turn_count = 0 means
    /// the row predates call tracking ("unknown", not "never called").
    mcp_calls: HashMap<String, i64>,
    /// Measured first-call context size (#152).
    baseline_tokens: i64,
    /// Real API-call count (#152).
    turn_count: i64,
    ended_at: DateTime<Utc>,
    /// "claude_code_hook" (default) or "desktop_mcp" (#82).
    source: String,
}

impl From<SessionRow> for SessionOut {
    fn from(r: SessionRow) -> Self {
        SessionOut {
            total_tokens: r.input_tokens + r.output_tokens + r.cache_creation_tokens,
            session_id: r.session_id,
            repo: r.repo,
            model: r.model,
            input_tokens: r.input_tokens,
            output_tokens: r.output_tokens,
            cache_read_tokens: r.cache_read_tokens,
            cache_creation_tokens: r.cache_creation_tokens,
            hook_overhead_tokens: r.hook_overhead_tokens,
            hook_overhead_breakdown: r.hook_overhead_breakdown.0,
            mcp_servers: r.mcp_servers.0,
            mcp_calls: r.mcp_calls.0,
            baseline_tokens: r.baseline_tokens,
            turn_count: r.turn_count,
            ended_at: r.ended_at,
            source: r.source,
        }
    }
}

#[derive(Deserialize)]
struct SessionsQuery {
    since: Option<String>,
    repo: Option<String>,
}

async fn list_sessions(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<SessionsQuery>,
) -> Result<Json<Vec<SessionOut>>, (StatusCode, String)> {
    let (user_id, _) = auth_supabase_user(&st, &headers).await?;
    let since = q.since.unwrap_or_else(|| "30d".to_string());
    let cutoff =
        parse_since(&since).ok_or((StatusCode::BAD_REQUEST, "invalid `since`".to_string()))?;
    let repo = q.repo.filter(|r| !r.is_empty());

    let rows: Vec<SessionRow> = sqlx::query_as(
        r#"
        select t.session_id, t.repo, t.model,
               t.input_tokens, t.output_tokens,
               t.cache_read_input_tokens as cache_read_tokens,
               t.cache_creation_input_tokens as cache_creation_tokens,
               t.hook_overhead_tokens, t.hook_overhead_breakdown, t.mcp_servers, t.mcp_calls,
               t.baseline_tokens, t.turn_count, t.ended_at, t.source
        from token_logs t
        left join repo_aliases a
               on a.user_id = t.user_id and a.repo = t.repo
        where t.user_id = $1
          and ($2::timestamptz is null or t.ended_at >= $2)
          and ($3::text is null
               or coalesce(a.group_name, t.repo) = $3
               -- raw drill-down only when the name is not a group (see repo_series)
               or (t.repo = $3 and not exists (
                   select 1 from repo_aliases g where g.user_id = $1 and g.group_name = $3)))
        order by t.ended_at desc
        limit 200
        "#,
    )
    .bind(user_id)
    .bind(cutoff)
    .bind(&repo)
    .fetch_all(&st.db)
    .await
    .map_err(internal)?;

    Ok(Json(
        rows.into_iter().map(SessionOut::from).collect::<Vec<_>>(),
    ))
}

// ---- GET /v1/session/:id : one session + its plugin overhead breakdown (#102) -

/// Session detail = list shape + the per-turn usage series for the Cost
/// Anatomy chart (#152). The series is detail-only — 200 list rows × 360
/// points would be needless payload.
#[derive(Serialize)]
struct SessionDetailOut {
    #[serde(flatten)]
    session: SessionOut,
    /// [[input, cache_read, cache_creation, output], ...] per API call.
    turn_usage: Vec<[i64; 4]>,
}

#[derive(sqlx::FromRow)]
struct SessionDetailRow {
    #[sqlx(flatten)]
    session: SessionRow,
    turn_usage: sqlx::types::Json<Vec<[i64; 4]>>,
}

async fn get_session(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<SessionDetailOut>, (StatusCode, String)> {
    let (user_id, _) = auth_supabase_user(&st, &headers).await?;

    let row: Option<SessionDetailRow> = sqlx::query_as(
        r#"
        select session_id, repo, model,
               input_tokens, output_tokens,
               cache_read_input_tokens as cache_read_tokens,
               cache_creation_input_tokens as cache_creation_tokens,
               hook_overhead_tokens, hook_overhead_breakdown, mcp_servers, mcp_calls,
               baseline_tokens, turn_count, turn_usage, ended_at, source
        from token_logs
        where user_id = $1 and session_id = $2
        "#,
    )
    .bind(user_id)
    .bind(&id)
    .fetch_optional(&st.db)
    .await
    .map_err(internal)?;

    let r = row.ok_or((StatusCode::NOT_FOUND, "session not found".to_string()))?;
    Ok(Json(SessionDetailOut {
        session: SessionOut::from(r.session),
        turn_usage: r.turn_usage.0,
    }))
}

// ---- GET /v1/export : CSV/JSON of the user's sessions (#29) -----------------

#[derive(Deserialize)]
struct ExportQuery {
    since: Option<String>,
    format: Option<String>,
}

#[derive(sqlx::FromRow, Serialize)]
struct ExportRow {
    session_id: String,
    repo: String,
    model: String,
    input_tokens: i64,
    output_tokens: i64,
    cache_read_input_tokens: i64,
    cache_creation_input_tokens: i64,
    ended_at: DateTime<Utc>,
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

async fn export(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<ExportQuery>,
) -> Result<axum::response::Response, (StatusCode, String)> {
    use axum::response::IntoResponse;
    let (user_id, _) = auth_supabase_user(&st, &headers).await?;
    let since = q.since.unwrap_or_else(|| "30d".to_string());
    let cutoff =
        parse_since(&since).ok_or((StatusCode::BAD_REQUEST, "invalid `since`".to_string()))?;

    let rows: Vec<ExportRow> = sqlx::query_as(
        r#"
        select session_id, repo, coalesce(model, '') as model,
               input_tokens, output_tokens, cache_read_input_tokens, cache_creation_input_tokens, ended_at
        from token_logs
        where user_id = $1 and ($2::timestamptz is null or ended_at >= $2)
        order by ended_at desc
        "#,
    )
    .bind(user_id)
    .bind(cutoff)
    .fetch_all(&st.db)
    .await
    .map_err(internal)?;

    if q.format.as_deref() == Some("json") {
        return Ok(Json(rows).into_response());
    }

    let mut csv = String::from(
        "session_id,repo,model,input_tokens,output_tokens,cache_read_tokens,cache_creation_tokens,ended_at\n",
    );
    for r in &rows {
        csv.push_str(&format!(
            "{},{},{},{},{},{},{},{}\n",
            csv_field(&r.session_id),
            csv_field(&r.repo),
            csv_field(&r.model),
            r.input_tokens,
            r.output_tokens,
            r.cache_read_input_tokens,
            r.cache_creation_input_tokens,
            r.ended_at.to_rfc3339()
        ));
    }
    Ok(axum::response::Response::builder()
        .header("content-type", "text/csv; charset=utf-8")
        .header(
            "content-disposition",
            "attachment; filename=\"tokenmoth-export.csv\"",
        )
        .body(axum::body::Body::from(csv))
        .unwrap())
}

// ---- Supabase OAuth auth (#21): validate a Supabase JWT → local user --------

#[derive(serde::Deserialize)]
struct SupabaseClaims {
    sub: String, // supabase auth user id (uuid)
    #[serde(default)]
    email: Option<String>,
    #[allow(dead_code)] // validated by jsonwebtoken, not read directly
    exp: usize,
    /// Supabase Auth session this access token belongs to (`auth.sessions.id`).
    #[serde(default)]
    session_id: Option<String>,
}

#[derive(Serialize)]
struct Me {
    user_id: uuid::Uuid,
    email: Option<String>,
}

/// `GET /v1/me` — verifies the caller's Supabase JWT and returns the linked
/// local user (creating it on first login). The frontend uses this to confirm a
/// session works end-to-end against the API.
async fn me(
    State(st): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Me>, (StatusCode, String)> {
    let (user_id, email) = auth_supabase_user(&st, &headers).await?;
    Ok(Json(Me { user_id, email }))
}

/// `DELETE /v1/me` — erase the caller's account (DSGVO Art. 17, #116, #328).
/// 1. The `users` row; it cascades to `api_keys`, `token_logs` and
///    `repo_aliases`, so all data held by this service is removed.
/// 2. Then the Supabase Auth user (email, identities, sessions) through the
///    admin API with the secret key: last, so a failure leaves a sign-in that
///    can retry, never data without a sign-in. Without Supabase auth
///    (`auth_admin` unset, self-hosted) there is no such user.
/// 3. Once more the `users` row of that Supabase user, in case a parallel
///    request recreated it between 1 and 2.
///
/// Each step is idempotent: a retry after step 2 failed finds no rows (or the
/// empty row its own sign-in just made) and an Auth user that may be gone.
/// The user id comes from the verified JWT, never from the request.
async fn delete_me(
    State(st): State<AppState>,
    headers: HeaderMap,
) -> Result<StatusCode, (StatusCode, String)> {
    let (user_id, supa_uid, _) = auth_supabase_ids(&st, &headers).await?;
    sqlx::query("delete from users where id = $1")
        .bind(user_id)
        .execute(&st.db)
        .await
        .map_err(internal)?;
    if let Some(admin) = &st.auth_admin {
        admin.delete_user(supa_uid).await.map_err(|e| {
            // The Supabase user id (no email) lets an operator finish the job.
            tracing::error!(error = %e, auth_user = %supa_uid,
                "account rows deleted, sign-in user not deleted");
            (
                StatusCode::BAD_GATEWAY,
                "account deletion incomplete, try again".to_string(),
            )
        })?;
        // A request of this user that ran between step 1 and 2 (another tab)
        // passed the session check and made a new `users` row. With the Auth
        // user and its sessions gone, only a request already past its session
        // check can still insert one: a window of milliseconds.
        sqlx::query("delete from users where supabase_user_id = $1")
            .bind(supa_uid)
            .execute(&st.db)
            .await
            .map_err(internal)?;
    }
    Ok(StatusCode::NO_CONTENT)
}

/// Validate a Supabase JWT (ES256 via JWKS, or legacy HS256 via the secret) and
/// resolve it to a local `users.id`, creating/linking the user on first sight.
// ---- GET/PUT /v1/budget : per-user monthly budget + month-to-date spend (#30)

#[derive(Serialize)]
struct BudgetOut {
    budget_usd: f64,
    /// Month-to-date spend (calendar month, server clock).
    spend_usd: f64,
    /// spend / budget * 100, one decimal. 0 when no budget set.
    pct: f64,
}

async fn get_budget(
    State(st): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<BudgetOut>, (StatusCode, String)> {
    let (user_id, _) = auth_supabase_user(&st, &headers).await?;
    let budget: f64 = sqlx::query_scalar("select budget_usd from users where id = $1")
        .bind(user_id)
        .fetch_one(&st.db)
        .await
        .map_err(internal)?;
    // Month-to-date spend priced PER MODEL via the same rollup + cost_for the
    // dashboard hero uses (#72), so the budget banner and the hero figure agree.
    let month_start = {
        use chrono::{Datelike, TimeZone};
        let now = Utc::now();
        Utc.with_ymd_and_hms(now.year(), now.month(), 1, 0, 0, 0)
            .unwrap()
    };
    let model_rows: Vec<ModelRow> = sqlx::query_as(MODEL_ROLLUP_SQL)
        .bind(user_id)
        .bind(month_start)
        .fetch_all(&st.db)
        .await
        .map_err(internal)?;
    let spend_raw: f64 = model_rows
        .iter()
        .map(|r| {
            cost_for(
                Some(&r.model),
                r.input_tokens,
                r.output_tokens,
                r.cache_read_tokens,
                r.cache_creation_tokens,
            )
        })
        .sum();
    let spend = (spend_raw * 100.0).round() / 100.0;
    let pct = if budget > 0.0 {
        (spend / budget * 1000.0).round() / 10.0
    } else {
        0.0
    };
    Ok(Json(BudgetOut {
        budget_usd: budget,
        spend_usd: spend,
        pct,
    }))
}

#[derive(Deserialize)]
struct BudgetIn {
    /// null clears the budget (stored as 0 = no budget set).
    budget_usd: Option<f64>,
}

async fn put_budget(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(b): Json<BudgetIn>,
) -> Result<Json<BudgetOut>, (StatusCode, String)> {
    let (user_id, _) = auth_supabase_user(&st, &headers).await?;
    let budget_usd = b.budget_usd.unwrap_or(0.0);
    if !budget_usd.is_finite() || budget_usd < 0.0 || budget_usd > 1_000_000.0 {
        return Err((
            StatusCode::BAD_REQUEST,
            "budget_usd must be a finite value between 0 and 1000000".to_string(),
        ));
    }
    sqlx::query("update users set budget_usd = $1 where id = $2")
        .bind(budget_usd)
        .bind(user_id)
        .execute(&st.db)
        .await
        .map_err(internal)?;
    get_budget(State(st), headers).await
}

/// Lowercase hex encoding — used by `hash_key` to fingerprint API keys.
fn hex_lower(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(char::from_digit((b >> 4) as u32, 16).unwrap());
        s.push(char::from_digit((b & 0xf) as u32, 16).unwrap());
    }
    s
}

async fn auth_supabase_user(
    st: &AppState,
    headers: &HeaderMap,
) -> Result<(uuid::Uuid, Option<String>), (StatusCode, String)> {
    let (user_id, _, email) = auth_supabase_ids(st, headers).await?;
    Ok((user_id, email))
}

/// `auth_supabase_user` plus the Supabase Auth user id (the JWT's `sub`):
/// (local `users.id`, Supabase user id, email).
async fn auth_supabase_ids(
    st: &AppState,
    headers: &HeaderMap,
) -> Result<(uuid::Uuid, uuid::Uuid, Option<String>), (StatusCode, String)> {
    let token = bearer(headers).ok_or((StatusCode::UNAUTHORIZED, "missing token".to_string()))?;
    let secret = std::env::var("SUPABASE_JWT_SECRET")
        .ok()
        .filter(|s| !s.is_empty());

    let claims = decode_supabase_jwt(&token, &st.jwks, secret.as_deref()).map_err(|e| {
        // The library's reason goes to the logs only, never into the body.
        // Logged with Debug: it can quote the unverified token, and Debug
        // escapes newlines, so a caller cannot forge log lines.
        // A token without a dot is no JWT but a CLI api key on its way
        // through `auth_any`: expected there, so not a warning.
        if token.contains('.') {
            tracing::warn!(error = ?e, "JWT rejected");
        } else {
            tracing::debug!(error = ?e, "bearer token is not a JWT");
        }
        (StatusCode::UNAUTHORIZED, "invalid token".to_string())
    })?;

    let supa_uid = uuid::Uuid::parse_str(&claims.sub)
        .map_err(|_| (StatusCode::UNAUTHORIZED, "bad subject".to_string()))?;
    if st.check_sessions {
        // A JWT stays valid until it expires; the session behind it may not
        // (sign-out everywhere, an admin revoke, a deleted user).
        let sid = claims
            .session_id
            .as_deref()
            .and_then(|s| uuid::Uuid::parse_str(s).ok())
            .ok_or((StatusCode::UNAUTHORIZED, "session ended".to_string()))?;
        let live = session_live(&st.db, sid, supa_uid)
            .await
            .map_err(internal)?;
        if !live {
            return Err((StatusCode::UNAUTHORIZED, "session ended".to_string()));
        }
    }
    let user_id = get_or_create_user(&st.db, supa_uid, claims.email.as_deref())
        .await
        .map_err(internal)?;
    Ok((user_id, supa_uid, claims.email))
}

/// The session check is on when Supabase auth is configured: the JWKS URL or
/// the HS256 secret is set and non-empty (without either, no JWT verifies).
fn session_check_wanted(var: impl Fn(&str) -> Option<String>) -> bool {
    ["SUPABASE_URL", "SUPABASE_JWT_SECRET"]
        .iter()
        .any(|k| var(k).is_some_and(|v| !v.is_empty()))
}

/// True when Supabase Auth still holds the session `sid` for user `uid` and it
/// has not passed its `not_after` (time-boxed sessions). One primary-key lookup.
async fn session_live(db: &PgPool, sid: uuid::Uuid, uid: uuid::Uuid) -> sqlx::Result<bool> {
    sqlx::query_scalar(
        "select exists (select 1 from auth.sessions
                         where id = $1 and user_id = $2
                           and (not_after is null or not_after > now()))",
    )
    .bind(sid)
    .bind(uid)
    .fetch_one(db)
    .await
}

/// Startup probe for the session check: the API's role can read the columns
/// `session_live` uses.
async fn sessions_readable(db: &PgPool) -> sqlx::Result<()> {
    sqlx::query("select id, user_id, not_after from auth.sessions limit 0")
        .execute(db)
        .await
        .map(|_| ())
}

/// Verify a Supabase JWT. ES256 → JWKS key matching the header `kid`;
/// HS256 → the shared secret. Audience must be `authenticated`.
fn decode_supabase_jwt(
    token: &str,
    jwks: &[(String, jsonwebtoken::DecodingKey)],
    secret: Option<&str>,
) -> Result<SupabaseClaims, jsonwebtoken::errors::Error> {
    use jsonwebtoken::errors::ErrorKind;
    use jsonwebtoken::{decode, decode_header, Algorithm, DecodingKey, Validation};

    let header = decode_header(token)?;
    let claims = match header.alg {
        Algorithm::ES256 => {
            let kid = header.kid.ok_or(ErrorKind::InvalidKeyFormat)?;
            let key = jwks
                .iter()
                .find(|(k, _)| *k == kid)
                .map(|(_, d)| d)
                .ok_or(ErrorKind::InvalidKeyFormat)?;
            let mut v = Validation::new(Algorithm::ES256);
            v.set_audience(&["authenticated"]);
            decode::<SupabaseClaims>(token, key, &v)?.claims
        }
        Algorithm::HS256 => {
            let secret = secret.ok_or(ErrorKind::InvalidKeyFormat)?;
            let key = DecodingKey::from_secret(secret.as_bytes())?;
            let mut v = Validation::new(Algorithm::HS256);
            v.set_audience(&["authenticated"]);
            decode::<SupabaseClaims>(token, &key, &v)?.claims
        }
        _ => return Err(ErrorKind::InvalidAlgorithm.into()),
    };
    Ok(claims)
}

/// Fetch the Supabase JWKS (ES256 public keys) once at startup. Empty on failure
/// (HS256 still works via the secret). Requires `SUPABASE_URL`.
async fn load_jwks() -> Vec<(String, jsonwebtoken::DecodingKey)> {
    let Ok(url) = std::env::var("SUPABASE_URL") else {
        return Vec::new();
    };
    let endpoint = format!(
        "{}/auth/v1/.well-known/jwks.json",
        url.trim_end_matches('/')
    );
    let set: jsonwebtoken::jwk::JwkSet = match reqwest::get(&endpoint).await {
        Ok(r) => match r.json().await {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!("JWKS parse failed: {e}");
                return Vec::new();
            }
        },
        Err(e) => {
            tracing::warn!("JWKS fetch failed: {e}");
            return Vec::new();
        }
    };
    set.keys
        .iter()
        .filter_map(|jwk| {
            let kid = jwk.common.key_id.clone()?;
            jsonwebtoken::DecodingKey::from_jwk(jwk)
                .ok()
                .map(|d| (kid, d))
        })
        .collect()
}

/// Find the local user for a Supabase auth id, or create/link one.
async fn get_or_create_user(
    db: &PgPool,
    supa_uid: uuid::Uuid,
    email: Option<&str>,
) -> anyhow::Result<uuid::Uuid> {
    if let Some(id) =
        sqlx::query_scalar::<_, uuid::Uuid>("select id from users where supabase_user_id = $1")
            .bind(supa_uid)
            .fetch_optional(db)
            .await?
    {
        return Ok(id);
    }
    let email = email
        .filter(|e| !e.is_empty())
        .map(|e| e.to_string())
        .unwrap_or_else(|| format!("{supa_uid}@users.tokenmoth"));
    // Link by email if that user already exists, else create.
    let id: uuid::Uuid = sqlx::query_scalar(
        "insert into users (email, supabase_user_id) values ($1, $2)
         on conflict (email) do update set supabase_user_id = excluded.supabase_user_id
         returning id",
    )
    .bind(&email)
    .bind(supa_uid)
    .fetch_one(db)
    .await?;
    Ok(id)
}

/// Resolve the caller via EITHER auth scheme: a Supabase JWT (web dashboard) or
/// a Bearer api key (the `tokenmoth` CLI). Both arrive as `Authorization: Bearer
/// <token>`; we try the JWT first (a CLI key fails JWT header decode cheaply) and
/// fall back to the api-key table. Used by endpoints both front-ends drive, e.g.
/// repo grouping (#224).
async fn auth_any(st: &AppState, headers: &HeaderMap) -> Result<uuid::Uuid, (StatusCode, String)> {
    match auth_supabase_user(st, headers).await {
        Ok((uid, _)) => return Ok(uid),
        // Only a rejected JWT falls back to the key lookup; a database error
        // stays a 500 instead of reading as "invalid api key" (signed out).
        Err((code, msg)) if code != StatusCode::UNAUTHORIZED => return Err((code, msg)),
        Err(_) => {}
    }
    auth_user(&st.db, headers).await
}

/// Shared Bearer-key → user_id resolution.
async fn auth_user(db: &PgPool, headers: &HeaderMap) -> Result<uuid::Uuid, (StatusCode, String)> {
    let key =
        bearer(headers).ok_or((StatusCode::UNAUTHORIZED, "missing bearer token".to_string()))?;
    sqlx::query_scalar("select user_id from api_keys where key_hash = $1 and revoked_at is null")
        .bind(hash_key(&key))
        .fetch_optional(db)
        .await
        .map_err(internal)?
        .ok_or((StatusCode::UNAUTHORIZED, "invalid api key".to_string()))
}

fn bearer(h: &HeaderMap) -> Option<String> {
    h.get("authorization")?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
        .map(|s| s.to_string())
}

/// Last path segment, separator-agnostic (POSIX `/` and Windows `\`). A bare
/// drive root like `D:\` reduces to `D:`, which `clean_repo` then rejects.
fn repo_from_path(p: &str) -> String {
    p.trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or("unknown")
        .to_string()
}

/// True when `name` is not a real project name: empty, a relative marker, a
/// drive/filesystem root, a bare drive letter, or still path-like.
fn is_repo_rootish(name: &str) -> bool {
    let n = name.trim();
    if n.is_empty() || n == "." || n == ".." || n == "~" {
        return true;
    }
    if n.contains('/') || n.contains('\\') {
        return true;
    }
    let b = n.as_bytes();
    n.len() == 2 && b[0].is_ascii_alphabetic() && b[1] == b':'
}

/// Server-side guard (defense in depth): the CLI already sends a clean repo
/// basename, but an old or buggy client could send a path or a drive/fs root
/// (e.g. `D:\`). Reduce to a basename and coerce anything root-ish to "unknown"
/// so such values never poison the per-repo rollups (#217). A home directory is
/// "unknown" too: its name is the username.
fn clean_repo(raw: &str) -> String {
    let raw = raw.trim();
    let name = repo_from_path(raw);
    if is_home(raw) || is_repo_rootish(&name) || hides_username(&name) {
        "unknown".to_string()
    } else {
        name
    }
}

fn has_separator(s: &str) -> bool {
    s.contains(['/', '\\'])
}

/// `Users/<name>` or `home/<name>` at a filesystem root. A folder called `home`
/// deeper down is an ordinary parent. Same rule as in the CLI.
fn is_home(path: &str) -> bool {
    let segments: Vec<&str> = path.split(['/', '\\']).filter(|s| !s.is_empty()).collect();
    let [root @ .., parent, _name] = segments.as_slice() else {
        return false;
    };
    // "C:", "file:", the "c" of "/mnt/c" and "/c", and the known mount points.
    let is_root = |s: &&str| {
        s.ends_with(':')
            || s.len() == 1
            || [
                "mnt", "cygdrive", "var", "usr", "export", "System", "Volumes", "Data",
            ]
            .contains(s)
    };
    let absolute = path.starts_with(['/', '\\']) || segments[0].ends_with(':');
    // `\\wsl$\<distro>` and `/Volumes/<disk>`.
    let named = root.len() == 2
        && (root[0].to_ascii_lowercase().starts_with("wsl") || root[0] == "Volumes");
    absolute
        && (parent.eq_ignore_ascii_case("users") || parent.eq_ignore_ascii_case("home"))
        && (named || root.iter().all(is_root))
}

/// `~name`, or a whole path folded into one name the way Claude Code names its
/// project folders (`-Users-name-repo`, `-mnt-c-Users-name-repo`, `C--Users-name-repo`).
fn hides_username(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    let folded = n.starts_with('-') || n.as_bytes().get(1..3) == Some(b"--");
    n.starts_with('~') || (folded && (n.contains("-users-") || n.contains("-home-")))
}

/// POSIX, `~/`, UNC, drive (`C:\`) or `file:` path.
fn is_absolute_path(s: &str) -> bool {
    let s = s.trim();
    let b = s.as_bytes();
    s.starts_with(['/', '\\', '~'])
        || s.to_ascii_lowercase().starts_with("file:")
        || hides_username(s)
        || (b.len() > 2
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
            && matches!(b[2], b'/' | b'\\'))
}

/// `clean_repo` for fields that are not a repo (model, source, hook and MCP
/// names): a value without a separator stays exactly as it was sent.
fn clean_name(raw: &str) -> String {
    if has_separator(raw) || hides_username(raw) {
        clean_repo(raw)
    } else {
        raw.to_string()
    }
}

/// `clean_name` on every key; entries that end up under one name are merged.
fn clean_keys<V>(map: HashMap<String, V>, add: impl Fn(&mut V, V)) -> HashMap<String, V> {
    let mut out: HashMap<String, V> = HashMap::new();
    for (k, v) in map {
        match out.entry(clean_name(&k)) {
            std::collections::hash_map::Entry::Occupied(mut e) => add(e.get_mut(), v),
            std::collections::hash_map::Entry::Vacant(e) => {
                e.insert(v);
            }
        }
    }
    out
}

/// Map an internal error to a generic 500. The real error goes to the logs
/// only — never into the response body (audit: error detail leak).
fn internal<E: std::fmt::Display>(e: E) -> (StatusCode, String) {
    tracing::error!(error = %e, "internal server error");
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        "internal error".to_string(),
    )
}

#[cfg(test)]
mod db_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn session_tracked_sends_no_repo_name() {
        let t: Telemetry = serde_json::from_value(serde_json::json!({
            "session_id": "s1",
            "project_path": "client-x",
            "repo": "client-x",
            "model": "claude-opus-5-5",
            "input_tokens": 1,
        }))
        .unwrap();
        let props = session_tracked_props(&t);
        let mut keys: Vec<_> = props.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        assert_eq!(
            keys,
            [
                "cache_creation_input_tokens",
                "cache_read_input_tokens",
                "input_tokens",
                "model",
                "output_tokens",
            ]
        );
        assert!(!props.to_string().contains("client-x"));
    }

    fn suggest(repos: &[(&str, i64)], aliases: &[(&str, &str)]) -> Vec<(String, Vec<String>)> {
        let repos = repos
            .iter()
            .map(|(r, n)| RepoCountRow {
                repo: r.to_string(),
                sessions: *n,
            })
            .collect();
        let aliases: Vec<AliasRow> = aliases
            .iter()
            .map(|(r, g)| AliasRow {
                repo: r.to_string(),
                group_name: g.to_string(),
            })
            .collect();
        suggest_groups(repos, &aliases)
            .into_iter()
            .map(|s| (s.proposed_group, s.members))
            .collect()
    }

    fn pair(group: &str, members: &[&str]) -> (String, Vec<String>) {
        (
            group.to_string(),
            members.iter().map(|m| m.to_string()).collect(),
        )
    }

    #[test]
    fn repo_name_key_ignores_case_and_separators_only() {
        for n in [
            "tokenmoth",
            "token-moth",
            "Token_Moth",
            "token.moth",
            "TOKEN moth",
        ] {
            assert_eq!(repo_name_key(n), "tokenmoth", "{n}");
        }
        assert_ne!(repo_name_key("app-1-2"), repo_name_key("app-12"));
        assert_eq!(repo_name_key("app-2"), repo_name_key("app2"));
        assert_ne!(repo_name_key("api"), repo_name_key("app"));
        assert_eq!(repo_name_key("-_."), "");
    }

    #[test]
    fn suggestions_name_the_group_after_the_most_used_spelling() {
        assert_eq!(
            suggest(
                &[
                    ("TokenMoth", 1),
                    ("token-moth", 2),
                    ("tokenmoth", 9),
                    ("api", 5),
                    ("app", 5)
                ],
                &[]
            ),
            [pair("tokenmoth", &["tokenmoth", "token-moth", "TokenMoth"])]
        );
    }

    #[test]
    fn suggestions_skip_unknown_grouped_and_unusable_names() {
        assert!(suggest(&[("unknown", 3), ("Unknown", 1)], &[]).is_empty());
        assert!(suggest(&[("-", 3), ("_", 1)], &[]).is_empty());
        assert!(suggest(&[("a b", 3), ("a/b", 1), ("ab ", 1)], &[]).is_empty());
        // Both spellings are covered: one is the group's name, one its member.
        let group = [("token-moth", "tokenmoth")];
        assert!(suggest(&[("tokenmoth", 3), ("token-moth", 1)], &group).is_empty());
    }

    #[test]
    fn suggestions_extend_the_one_matching_group() {
        let repos = [("tokenmoth", 3), ("token-moth", 1), ("TokenMoth", 1)];
        assert_eq!(
            suggest(&repos, &[("token-moth", "tokenmoth")]),
            [pair("tokenmoth", &["TokenMoth"])]
        );
        // Matched through a member, the group keeps its own name.
        assert_eq!(
            suggest(&repos, &[("token-moth", "moth"), ("tokenmoth", "moth")]),
            [pair("moth", &["TokenMoth"])]
        );
        // Two groups hold the name: no clear target, no suggestion.
        assert!(suggest(&repos, &[("token-moth", "a"), ("tokenmoth", "b")]).is_empty());
    }

    #[test]
    fn session_check_follows_supabase_auth_config() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |k: &str| {
                pairs
                    .iter()
                    .find(|(n, _)| *n == k)
                    .map(|(_, v)| v.to_string())
            }
        };
        assert!(!session_check_wanted(env(&[])));
        assert!(!session_check_wanted(env(&[
            ("SUPABASE_URL", ""),
            ("SUPABASE_JWT_SECRET", "")
        ])));
        assert!(session_check_wanted(env(&[(
            "SUPABASE_URL",
            "http://127.0.0.1:55421"
        )])));
        assert!(session_check_wanted(env(&[("SUPABASE_JWT_SECRET", "s")])));
    }

    #[test]
    fn rate_limiter_caps_burst_then_refills() {
        let rl = RateLimiter::per_minute(60.0); // capacity 60, 1 token/sec
        let t0 = Instant::now();
        // Drain the full bucket of 60.
        for _ in 0..60 {
            assert!(rl.check("k", t0));
        }
        // 61st in the same instant is rejected.
        assert!(!rl.check("k", t0));
        // After 1s, exactly one token has refilled.
        let t1 = t0 + Duration::from_secs(1);
        assert!(rl.check("k", t1));
        assert!(!rl.check("k", t1));
    }

    #[test]
    fn rate_limiter_is_per_key() {
        let rl = RateLimiter::per_minute(1.0); // capacity 1
        let t0 = Instant::now();
        assert!(rl.check("a", t0));
        assert!(!rl.check("a", t0)); // a exhausted
        assert!(rl.check("b", t0)); // b independent
    }

    #[test]
    fn cost_rounds_to_cents() {
        // 1M input @ $5 = $5.00 exactly.
        assert_eq!(cost_usd(1_000_000, 0, 0, 0), 5.0);
        assert_eq!(cost_usd(0, 0, 0, 0), 0.0);
    }

    #[test]
    fn api_cost_prices_per_model_family() {
        // 1M input + 1M output, by family.
        assert_eq!(
            cost_for(Some("claude-opus-4-8"), 1_000_000, 1_000_000, 0, 0),
            30.0
        ); // 5 + 25
        assert_eq!(
            cost_for(Some("claude-sonnet-4-6"), 1_000_000, 1_000_000, 0, 0),
            18.0
        ); // 3 + 15
        assert_eq!(
            cost_for(Some("claude-haiku-4-5"), 1_000_000, 1_000_000, 0, 0),
            6.0
        ); // 1 + 5
           // fable / mythos family → $10 / $50 per MTok.
        assert_eq!(
            cost_for(Some("claude-fable-5"), 1_000_000, 1_000_000, 0, 0),
            60.0
        ); // 10 + 50
        assert_eq!(
            cost_for(Some("claude-mythos-1"), 1_000_000, 1_000_000, 0, 0),
            60.0
        );
        // null/unknown → Opus fallback.
        assert_eq!(cost_for(None, 1_000_000, 0, 0, 0), 5.0);
        assert_eq!(cost_for(Some("mystery"), 1_000_000, 0, 0, 0), 5.0);
        // cache read = 10% input, cache write = 125% input (Opus).
        assert!((cost_for(Some("opus"), 0, 0, 1_000_000, 1_000_000) - (0.5 + 6.25)).abs() < 1e-9);
        // cache multipliers track the family's input price (fable).
        assert!((cost_for(Some("fable"), 0, 0, 1_000_000, 1_000_000) - (1.0 + 12.5)).abs() < 1e-9);
    }

    #[test]
    fn repo_from_path_basename() {
        assert_eq!(repo_from_path("/a/b/myrepo/"), "myrepo");
        assert_eq!(repo_from_path("D:\\tokenmoth\\"), "tokenmoth");
        assert_eq!(repo_from_path("C:\\a\\b"), "b");
        assert_eq!(repo_from_path("D:\\"), "D:");
        assert_eq!(repo_from_path(""), "unknown");
    }

    #[test]
    fn safe_tz_accepts_valid_iana_and_falls_back() {
        assert_eq!(safe_tz(&Some("Europe/Berlin".into())), "Europe/Berlin");
        assert_eq!(
            safe_tz(&Some("America/Los_Angeles".into())),
            "America/Los_Angeles"
        );
        assert_eq!(safe_tz(&Some("UTC".into())), "UTC");
        // junk / injection attempts / empty / missing -> UTC
        assert_eq!(safe_tz(&Some("Not/AZone".into())), "UTC");
        assert_eq!(safe_tz(&Some("'; drop table token_logs;--".into())), "UTC");
        assert_eq!(safe_tz(&Some(String::new())), "UTC");
        assert_eq!(safe_tz(&None), "UTC");
    }

    #[test]
    fn clean_repo_rejects_paths_and_drive_roots() {
        // Clean basenames pass through.
        assert_eq!(clean_repo("tokenmoth"), "tokenmoth");
        assert_eq!(clean_repo("D:\\sippd\\"), "sippd");
        assert_eq!(clean_repo("/home/x/proj"), "proj");
        // A home directory would store the username.
        assert_eq!(clean_repo("/Users/moth"), "unknown");
        assert_eq!(clean_repo("C:\\Users\\moth\\"), "unknown");
        assert_eq!(clean_repo("/srv/code/home/app"), "app");
        assert_eq!(clean_repo("home-assistant"), "home-assistant");
        // A label is free text; only an absolute path is one.
        assert!(!is_absolute_path("work / laptop"));
        assert!(!is_absolute_path("n/a"));
        // Drive/fs roots and path-like junk are coerced to "unknown".
        assert_eq!(clean_repo("D:\\"), "unknown");
        assert_eq!(clean_repo("C:"), "unknown");
        assert_eq!(clean_repo("/"), "unknown");
        assert_eq!(clean_repo(""), "unknown");
    }

    #[test]
    fn mask_key_shows_prefix_only() {
        // Stored prefix is `tm_` + first 8 chars of the body.
        assert_eq!(key_prefix("tm_0123456789abcdef"), "tm_01234567");
        assert_eq!(mask_key("tm_01234567"), "tm_0123…");
        assert_eq!(mask_key("tm_x"), "tm_…");
    }

    #[test]
    fn hash_key_is_sha256_hex() {
        // sha256("tm_user_123") — must match the pgcrypto backfill in 0013
        // (`encode(digest(key,'sha256'),'hex')`) and seed.sql.
        assert_eq!(
            hash_key("tm_user_123"),
            "ef3faa514ecbf9903cc35118a746c9e0b33c87c0e7ffa3a841c01c75fa4fa884"
        );
        // Stable + distinct per input.
        assert_eq!(hash_key("a"), hash_key("a"));
        assert_ne!(hash_key("a"), hash_key("b"));
    }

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

    // ---- decode_supabase_jwt: both schemes, each with the same cases ---------

    const JWT_SECRET: &str = "test-jwt-secret";
    const JWT_SUB: &str = "11111111-2222-3333-4444-555555555555";
    const FAR: u64 = 9_999_999_999;

    fn jwt_claims(aud: &str, exp: u64) -> serde_json::Value {
        serde_json::json!({
            "sub": JWT_SUB,
            "email": "dev@example.com",
            "aud": aud,
            "exp": exp,
        })
    }

    fn jwt_error(
        token: &str,
        jwks: &[(String, jsonwebtoken::DecodingKey)],
        secret: Option<&str>,
    ) -> jsonwebtoken::errors::ErrorKind {
        match decode_supabase_jwt(token, jwks, secret) {
            Ok(_) => panic!("token was accepted"),
            Err(e) => e.into_kind(),
        }
    }

    fn hs_token(alg: jsonwebtoken::Algorithm, claims: &serde_json::Value, secret: &str) -> String {
        use jsonwebtoken::{encode, EncodingKey, Header};
        let key = EncodingKey::from_secret(secret.as_bytes()).unwrap();
        encode(&Header::new(alg), claims, &key).unwrap()
    }

    type EcKeys = (
        jsonwebtoken::EncodingKey,
        (String, jsonwebtoken::DecodingKey),
    );

    /// A fresh EC key for `alg`: the signing half, and the public half the way
    /// `load_jwks` gets it (JWKS JSON, then `DecodingKey::from_jwk`).
    fn ec_key(alg: jsonwebtoken::Algorithm, kid: &str) -> EcKeys {
        use aws_lc_rs::signature::{
            EcdsaKeyPair, ECDSA_P256_SHA256_FIXED_SIGNING, ECDSA_P384_SHA384_FIXED_SIGNING,
        };
        use jsonwebtoken::jwk::{Jwk, JwkSet};
        let curve = match alg {
            jsonwebtoken::Algorithm::ES256 => &ECDSA_P256_SHA256_FIXED_SIGNING,
            jsonwebtoken::Algorithm::ES384 => &ECDSA_P384_SHA384_FIXED_SIGNING,
            _ => panic!("not an EC algorithm: {alg:?}"),
        };
        let der =
            EcdsaKeyPair::generate_pkcs8(curve, &aws_lc_rs::rand::SystemRandom::new()).unwrap();
        let signing = jsonwebtoken::EncodingKey::from_ec_der(der.as_ref());
        let mut jwk = Jwk::from_encoding_key(&signing, alg).unwrap();
        jwk.common.key_id = Some(kid.to_string());
        let json = serde_json::to_string(&JwkSet { keys: vec![jwk] }).unwrap();
        let set: JwkSet = serde_json::from_str(&json).unwrap();
        let public = jsonwebtoken::DecodingKey::from_jwk(&set.keys[0]).unwrap();
        (signing, (kid.to_string(), public))
    }

    fn es256_key(kid: &str) -> EcKeys {
        ec_key(jsonwebtoken::Algorithm::ES256, kid)
    }

    fn es_token(
        kid: Option<&str>,
        claims: &serde_json::Value,
        key: &jsonwebtoken::EncodingKey,
    ) -> String {
        let mut header = jsonwebtoken::Header::new(jsonwebtoken::Algorithm::ES256);
        header.kid = kid.map(str::to_string);
        jsonwebtoken::encode(&header, claims, key).unwrap()
    }

    #[test]
    fn hs256_jwt_valid_expired_wrong_signature_wrong_audience() {
        use jsonwebtoken::{errors::ErrorKind, Algorithm::HS256};
        let good = hs_token(HS256, &jwt_claims("authenticated", FAR), JWT_SECRET);

        let ok = decode_supabase_jwt(&good, &[], Some(JWT_SECRET)).unwrap();
        assert_eq!(ok.email.as_deref(), Some("dev@example.com"));
        assert_eq!(ok.sub, JWT_SUB);

        let expired = hs_token(HS256, &jwt_claims("authenticated", 1), JWT_SECRET);
        assert!(matches!(
            jwt_error(&expired, &[], Some(JWT_SECRET)),
            ErrorKind::ExpiredSignature
        ));
        assert!(matches!(
            jwt_error(&good, &[], Some("wrong-secret")),
            ErrorKind::InvalidSignature
        ));
        let anon = hs_token(HS256, &jwt_claims("anon", FAR), JWT_SECRET);
        assert!(matches!(
            jwt_error(&anon, &[], Some(JWT_SECRET)),
            ErrorKind::InvalidAudience
        ));
        // No secret configured: HS256 is off. An empty one never becomes a key.
        for secret in [None, Some("")] {
            assert!(matches!(
                jwt_error(&good, &[], secret),
                ErrorKind::InvalidKeyFormat
            ));
        }
    }

    #[test]
    fn es256_jwt_valid_expired_wrong_signature_wrong_audience() {
        use jsonwebtoken::errors::ErrorKind;
        let (signing, public) = es256_key("k1");
        let (other_signing, _) = es256_key("k1");
        let jwks = [public];
        let claims = jwt_claims("authenticated", FAR);

        let ok = decode_supabase_jwt(&es_token(Some("k1"), &claims, &signing), &jwks, None);
        assert_eq!(ok.unwrap().sub, JWT_SUB);

        let expired = es_token(Some("k1"), &jwt_claims("authenticated", 1), &signing);
        assert!(matches!(
            jwt_error(&expired, &jwks, None),
            ErrorKind::ExpiredSignature
        ));
        let forged = es_token(Some("k1"), &claims, &other_signing);
        assert!(matches!(
            jwt_error(&forged, &jwks, None),
            ErrorKind::InvalidSignature
        ));
        let anon = es_token(Some("k1"), &jwt_claims("anon", FAR), &signing);
        assert!(matches!(
            jwt_error(&anon, &jwks, None),
            ErrorKind::InvalidAudience
        ));
        // The `kid` has to name a key of the set.
        for kid in [None, Some("k2")] {
            assert!(matches!(
                jwt_error(&es_token(kid, &claims, &signing), &jwks, None),
                ErrorKind::InvalidKeyFormat
            ));
        }
    }

    #[test]
    fn jwt_with_wrong_algorithm_is_rejected() {
        use jsonwebtoken::{errors::ErrorKind, Algorithm};
        let (signing, public) = es256_key("k1");
        let jwks = [public];
        let claims = jwt_claims("authenticated", FAR);

        // Correctly signed, but not with an algorithm the API accepts.
        for alg in [Algorithm::HS384, Algorithm::HS512] {
            assert!(matches!(
                jwt_error(&hs_token(alg, &claims, JWT_SECRET), &jwks, Some(JWT_SECRET)),
                ErrorKind::InvalidAlgorithm
            ));
        }
        let (signing384, public384) = ec_key(Algorithm::ES384, "k384");
        let mut header = jsonwebtoken::Header::new(Algorithm::ES384);
        header.kid = Some("k384".to_string());
        let es384 = jsonwebtoken::encode(&header, &claims, &signing384).unwrap();
        // The token and its key are fine: the library alone accepts them.
        let mut v = jsonwebtoken::Validation::new(Algorithm::ES384);
        v.set_audience(&["authenticated"]);
        assert!(jsonwebtoken::decode::<SupabaseClaims>(&es384, &public384.1, &v).is_ok());
        assert!(matches!(
            jwt_error(&es384, &[public384], None),
            ErrorKind::InvalidAlgorithm
        ));
        // A key of the set that is not an EC key does not verify ES256.
        let hmac = jsonwebtoken::DecodingKey::from_secret(JWT_SECRET.as_bytes()).unwrap();
        assert!(matches!(
            jwt_error(
                &es_token(Some("k1"), &claims, &signing),
                &[("k1".to_string(), hmac)],
                None
            ),
            ErrorKind::InvalidKeyFormat
        ));
        // The header's algorithm swapped after signing, in both directions.
        let swap = |token: &str, header: &str| {
            let (_, rest) = token.split_once('.').unwrap();
            format!("{header}.{rest}")
        };
        let es = es_token(Some("k1"), &claims, &signing);
        let hs = hs_token(Algorithm::HS256, &claims, JWT_SECRET);
        let es_header = es.split_once('.').unwrap().0;
        let hs_header = hs.split_once('.').unwrap().0;
        for token in [swap(&es, hs_header), swap(&hs, es_header)] {
            assert!(matches!(
                jwt_error(&token, &jwks, Some(JWT_SECRET)),
                ErrorKind::InvalidSignature
            ));
        }
        // {"alg":"none","typ":"JWT"} is not an algorithm the library knows.
        let none = swap(&hs, "eyJhbGciOiJub25lIiwidHlwIjoiSldUIn0");
        assert!(decode_supabase_jwt(&none, &jwks, Some(JWT_SECRET)).is_err());
    }

    // ---- Supabase Auth admin API (#328) -------------------------------------

    /// One request the mock Auth admin API received.
    #[derive(Clone, Debug)]
    pub(crate) struct Seen {
        pub method: String,
        pub path: String,
        pub apikey: Option<String>,
        pub bearer: Option<String>,
        pub body: String,
    }

    /// A stand-in for Supabase's Auth admin API on a loopback port: records
    /// every request and answers each with the current `reply`.
    pub(crate) struct MockAuth {
        pub url: String,
        pub seen: Arc<Mutex<Vec<Seen>>>,
        pub reply: Arc<Mutex<(u16, serde_json::Value)>>,
        pub on_request: OnRequest,
    }

    /// SQL the mock runs on a pool before it answers (a parallel request).
    type OnRequest = Arc<Mutex<Option<(PgPool, String)>>>;

    impl MockAuth {
        pub fn run_before_answer(&self, pool: &PgPool, sql: &str) {
            *self.on_request.lock().unwrap() = Some((pool.clone(), sql.to_string()));
        }
        pub fn answer(&self, status: u16, body: serde_json::Value) {
            *self.reply.lock().unwrap() = (status, body);
        }
        pub fn seen(&self) -> Vec<Seen> {
            self.seen.lock().unwrap().clone()
        }
    }

    pub(crate) const MOCK_KEY: &str = "sb_secret_mock-key";

    pub(crate) fn not_found() -> serde_json::Value {
        serde_json::json!({"code": 404, "error_code": "user_not_found", "msg": "User not found"})
    }

    pub(crate) async fn mock_auth(status: u16, body: serde_json::Value) -> MockAuth {
        use axum::extract::Request;
        use axum::response::IntoResponse;
        let seen = Arc::new(Mutex::new(Vec::new()));
        let reply = Arc::new(Mutex::new((status, body)));
        let on_request: OnRequest = Arc::new(Mutex::new(None));
        let (s2, r2, o2) = (seen.clone(), reply.clone(), on_request.clone());
        let app = Router::new().fallback(move |req: Request| {
            let (seen, reply, on) = (s2.clone(), r2.clone(), o2.clone());
            async move {
                let job = on.lock().unwrap().clone();
                if let Some((pool, sql)) = job {
                    sqlx::query(sqlx::AssertSqlSafe(sql))
                        .execute(&pool)
                        .await
                        .unwrap();
                }
                let (apikey, auth) = {
                    let h = |n: &str| {
                        req.headers()
                            .get(n)
                            .and_then(|v| v.to_str().ok())
                            .map(str::to_string)
                    };
                    (h("apikey"), h("authorization"))
                };
                let (method, path) = (req.method().to_string(), req.uri().path().to_string());
                let bytes = axum::body::to_bytes(req.into_body(), 1 << 16)
                    .await
                    .unwrap();
                seen.lock().unwrap().push(Seen {
                    method,
                    path,
                    apikey,
                    bearer: auth.and_then(|a| a.strip_prefix("Bearer ").map(str::to_string)),
                    body: String::from_utf8_lossy(&bytes).into_owned(),
                });
                let (status, body) = reply.lock().unwrap().clone();
                (StatusCode::from_u16(status).unwrap(), Json(body)).into_response()
            }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        MockAuth {
            url,
            seen,
            reply,
            on_request,
        }
    }

    #[test]
    fn auth_admin_needs_url_and_secret_key() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |k: &str| {
                pairs
                    .iter()
                    .find(|(n, _)| *n == k)
                    .map(|(_, v)| v.to_string())
            }
        };
        assert!(AuthAdmin::from_env(env(&[])).is_none());
        assert!(AuthAdmin::from_env(env(&[("SUPABASE_URL", "https://x.supabase.co")])).is_none());
        assert!(AuthAdmin::from_env(env(&[("SUPABASE_SECRET_KEY", "sb_secret_k")])).is_none());
        assert!(AuthAdmin::from_env(env(&[
            ("SUPABASE_URL", "https://x.supabase.co"),
            ("SUPABASE_SECRET_KEY", "  ")
        ]))
        .is_none());
        let a = AuthAdmin::from_env(env(&[
            ("SUPABASE_URL", "https://x.supabase.co/"),
            ("SUPABASE_SECRET_KEY", " sb_secret_k\n"),
        ]))
        .unwrap();
        assert_eq!(a.key, "sb_secret_k");
        assert_eq!(
            a.user_url(uuid::Uuid::nil()),
            "https://x.supabase.co/auth/v1/admin/users/00000000-0000-0000-0000-000000000000"
        );
    }

    #[tokio::test]
    async fn auth_admin_delete_sends_a_hard_delete_with_the_key() {
        let mock = mock_auth(200, serde_json::json!({})).await;
        let admin = AuthAdmin::new(&mock.url, MOCK_KEY);
        let uid = uuid::Uuid::new_v4();
        admin.delete_user(uid).await.unwrap();
        let seen = mock.seen();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].method, "DELETE");
        assert_eq!(seen[0].path, format!("/auth/v1/admin/users/{uid}"));
        assert_eq!(seen[0].apikey.as_deref(), Some(MOCK_KEY));
        assert_eq!(seen[0].bearer.as_deref(), Some(MOCK_KEY));
        let body: serde_json::Value = serde_json::from_str(&seen[0].body).unwrap();
        assert_eq!(body, serde_json::json!({"should_soft_delete": false}));
    }

    #[tokio::test]
    async fn auth_admin_delete_counts_a_missing_user_as_deleted_and_nothing_else() {
        let mock = mock_auth(404, not_found()).await;
        let admin = AuthAdmin::new(&mock.url, MOCK_KEY);
        let uid = uuid::Uuid::new_v4();
        admin.delete_user(uid).await.unwrap();
        // A 404 that is not GoTrue's "no such user" (wrong URL, a proxy page).
        mock.answer(404, serde_json::json!({"message": "no Route matched"}));
        assert!(matches!(
            admin.delete_user(uid).await,
            Err(AuthAdminError::Status(404))
        ));
        // The 2024-01-01 API version's error shape.
        mock.answer(
            404,
            serde_json::json!({"code": "user_not_found", "message": "User not found"}),
        );
        admin.delete_user(uid).await.unwrap();
        // A refused key is not retried; an outage is, twice.
        for (s, tries) in [(401, 1), (403, 1), (500, 3), (503, 3)] {
            mock.answer(s, serde_json::json!({"msg": "nope"}));
            let before = mock.seen().len();
            assert!(
                matches!(admin.delete_user(uid).await, Err(AuthAdminError::Status(x)) if x == s)
            );
            assert_eq!(mock.seen().len() - before, tries, "{s}");
        }
        // Nothing listens: unreachable (after the retries), and the error
        // text carries no key.
        let gone = AuthAdmin::new("http://127.0.0.1:9", MOCK_KEY);
        let e = gone.delete_user(uid).await.unwrap_err();
        assert!(matches!(e, AuthAdminError::Unreachable(_)));
        assert!(!e.to_string().contains(MOCK_KEY));
    }

    #[tokio::test]
    async fn auth_admin_probe_accepts_only_user_not_found() {
        let mock = mock_auth(404, not_found()).await;
        let admin = AuthAdmin::new(&mock.url, MOCK_KEY);
        admin.probe().await.unwrap();
        let seen = mock.seen();
        assert_eq!(seen[0].method, "GET");
        assert_eq!(
            seen[0].path,
            "/auth/v1/admin/users/00000000-0000-0000-0000-000000000000"
        );
        // A publishable key (403), a wrong key (401), a found user (200):
        // config errors. An outage (5xx, unreachable) is transient.
        for s in [401, 403, 200] {
            mock.answer(s, serde_json::json!({}));
            let e = admin.probe().await.unwrap_err();
            assert!(!e.transient(), "{s}");
        }
        mock.answer(503, serde_json::json!({}));
        assert!(admin.probe().await.unwrap_err().transient());
        let gone = AuthAdmin::new("http://127.0.0.1:9", MOCK_KEY);
        assert!(gone.probe().await.unwrap_err().transient());
        // A SUPABASE_URL without a scheme is a config error, not an outage.
        let typo = AuthAdmin::new("x.supabase.co", MOCK_KEY);
        let e = typo.probe().await.unwrap_err();
        assert!(matches!(e, AuthAdminError::BadConfig), "{e}");
        assert!(!e.transient());
    }
}
