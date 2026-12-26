//! Tokens split by model and price conditions: the one source of every cost
//! figure (dashboard, repos, series, budget), so the views cannot disagree.

use crate::pricing::{self, Tokens};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use std::collections::HashMap;
use std::hash::Hash;

/// The counting version (see migration 0019) from which totals are correct.
pub const CORRECT_COUNTING: i16 = 2;

/// Counted by a CLI before #344 and not imported again since. Desktop sessions
/// are reported by the model itself: importing cannot correct those.
pub fn is_old_estimate(counting_version: i16, source: &str) -> bool {
    counting_version < CORRECT_COUNTING && source != "desktop_mcp"
}

const MAX_BUCKETS: usize = 200;
const MAX_MODEL_LEN: usize = 200;

/// One entry of `token_logs.usage_buckets`, as the CLI sends it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Bucket {
    pub model: String,
    #[serde(default)]
    pub subagent: bool,
    #[serde(default)]
    pub fast: bool,
    #[serde(default)]
    pub over_100k: bool,
    #[serde(default)]
    pub input: i64,
    #[serde(default)]
    pub cache_read: i64,
    #[serde(default)]
    pub cache_write_5m: i64,
    #[serde(default)]
    pub cache_write_1h: i64,
    #[serde(default)]
    pub output: i64,
}

/// Check client-sent buckets against the row's totals
/// `[input, cache_read, cache_creation, output]`: cost is computed from the
/// buckets, tokens are shown from the totals, so they must be the same usage.
pub fn check_buckets(buckets: &[Bucket], totals: [i64; 4]) -> Result<(), &'static str> {
    if buckets.len() > MAX_BUCKETS || buckets.iter().any(|b| b.model.len() > MAX_MODEL_LEN) {
        return Err("usage_buckets too large");
    }
    let mut sums = [0i128; 4];
    for b in buckets {
        let counts = [
            b.input,
            b.cache_read,
            b.cache_write_5m,
            b.cache_write_1h,
            b.output,
        ];
        if counts.iter().any(|&n| n < 0) {
            return Err("token counts must be non-negative");
        }
        let [input, read, w5m, w1h, output] = counts.map(i128::from);
        for (sum, n) in sums.iter_mut().zip([input, read, w5m + w1h, output]) {
            *sum += n;
        }
    }
    if sums != totals.map(i128::from) {
        return Err("usage_buckets do not add up to the token totals");
    }
    Ok(())
}

/// `[input, cache_read, cache_creation, output]` of a session's subagents.
pub fn subagent_usage(buckets: &[Bucket]) -> [i64; 4] {
    buckets
        .iter()
        .filter(|b| b.subagent)
        .fold([0; 4], |[input, read, write, output], b| {
            [
                input + b.input,
                read + b.cache_read,
                write + b.cache_write_5m + b.cache_write_1h,
                output + b.output,
            ]
        })
}

/// `from` item: every `token_logs t` row joined to its usage `l`, one line per
/// model and price condition. Rows without buckets (older CLI) use the per-model
/// split, or the session's `model` where that is missing too; their cache writes
/// count as 5-minute ones, the only kind those CLI versions knew.
macro_rules! usage_lines {
    () => {
        r#"
        token_logs t cross join lateral (
            select b.model, b.subagent, b.fast, b.over_100k, b.input, b.cache_read,
                   b.cache_write_5m, b.cache_write_1h, b.output
            from jsonb_to_recordset(t.usage_buckets) as b(
                   model text, subagent boolean, fast boolean, over_100k boolean, input bigint,
                   cache_read bigint, cache_write_5m bigint, cache_write_1h bigint, output bigint)
            union all
            select e.key, false, false, false, (e.value->>0)::bigint, (e.value->>1)::bigint,
                   (e.value->>2)::bigint, 0, (e.value->>3)::bigint
            from jsonb_each(t.model_usage) e
            where t.usage_buckets = '[]'::jsonb
            union all
            select coalesce(nullif(t.model, ''), 'unknown'), false, false, false, t.input_tokens,
                   t.cache_read_input_tokens, t.cache_creation_input_tokens, 0, t.output_tokens
            where t.usage_buckets = '[]'::jsonb and t.model_usage = '{}'::jsonb
        ) l
        "#
    };
}

/// Per-model token rollup over a window. Binds $1 = user_id, $2 = cutoff.
pub const MODEL_ROLLUP_SQL: &str = concat!(
    r#"
        select l.model,
               count(distinct t.session_id)::bigint                             as sessions,
               coalesce(sum(l.input), 0)::bigint                                as input_tokens,
               coalesce(sum(l.output), 0)::bigint                               as output_tokens,
               coalesce(sum(l.cache_read), 0)::bigint                           as cache_read_tokens,
               coalesce(sum(l.cache_write_5m + l.cache_write_1h), 0)::bigint    as cache_creation_tokens
        from "#,
    usage_lines!(),
    r#"
        where t.user_id = $1 and ($2::timestamptz is null or t.ended_at >= $2)
        group by l.model
        order by coalesce(sum(l.input + l.output + l.cache_write_5m + l.cache_write_1h), 0) desc
    "#
);

const USAGE_SQL: &str = concat!(
    r#"
        select coalesce(a.group_name, t.repo) as repo,
               date_trunc($3, t.ended_at at time zone $4) at time zone $4 as day,
               l.model, l.subagent, l.fast, l.over_100k,
               coalesce(sum(l.input), 0)::bigint          as input,
               coalesce(sum(l.cache_read), 0)::bigint     as cache_read,
               coalesce(sum(l.cache_write_5m), 0)::bigint as cache_write_5m,
               coalesce(sum(l.cache_write_1h), 0)::bigint as cache_write_1h,
               coalesce(sum(l.output), 0)::bigint         as output
        from "#,
    usage_lines!(),
    r#"
        left join repo_aliases a on a.user_id = t.user_id and a.repo = t.repo
        where t.user_id = $1
          and ($2::timestamptz is null or t.ended_at >= $2)
          -- same repo-or-group rule as repo_series
          and ($5::text is null
               or coalesce(a.group_name, t.repo) = $5
               or (t.repo = $5 and not exists (
                   select 1 from repo_aliases g where g.user_id = $1 and g.group_name = $5)))
        group by 1, 2, 3, 4, 5, 6
    "#
);

/// One line per session, model and price condition; a session has at least one.
const EXPORT_SQL: &str = concat!(
    r#"
        select t.session_id, t.repo, coalesce(t.model, '') as session_model,
               t.input_tokens as session_input, t.output_tokens as session_output,
               t.cache_read_input_tokens as session_cache_read,
               t.cache_creation_input_tokens as session_cache_creation,
               t.ended_at, t.counting_version, t.source,
               l.model, l.subagent, l.fast, l.over_100k,
               l.input          as input_tokens,
               l.output         as output_tokens,
               l.cache_read     as cache_read_input_tokens,
               l.cache_write_5m as cache_creation_5m_input_tokens,
               l.cache_write_1h as cache_creation_1h_input_tokens
        from "#,
    usage_lines!(),
    r#"
        where t.user_id = $1 and ($2::timestamptz is null or t.ended_at >= $2)
        order by t.ended_at desc, t.session_id, l.subagent, l.model, l.fast, l.over_100k
    "#
);

#[derive(sqlx::FromRow, Serialize)]
pub struct ExportLine {
    pub model: String,
    pub subagent: bool,
    pub fast: bool,
    pub over_100k: bool,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_input_tokens: i64,
    pub cache_creation_5m_input_tokens: i64,
    pub cache_creation_1h_input_tokens: i64,
}

/// A usage line with the session it belongs to.
#[derive(sqlx::FromRow)]
pub struct ExportUsageRow {
    pub session_id: String,
    pub repo: String,
    pub session_model: String,
    pub session_input: i64,
    pub session_output: i64,
    pub session_cache_read: i64,
    pub session_cache_creation: i64,
    pub ended_at: DateTime<Utc>,
    pub counting_version: i16,
    pub source: String,
    #[sqlx(flatten)]
    pub line: ExportLine,
}

/// Every session of the user since `cutoff`, newest first, its lines in a row.
pub async fn export_rows(
    db: impl sqlx::PgExecutor<'_>,
    user_id: uuid::Uuid,
    cutoff: Option<DateTime<Utc>>,
) -> Result<Vec<ExportUsageRow>, sqlx::Error> {
    sqlx::query_as(EXPORT_SQL)
        .bind(user_id)
        .bind(cutoff)
        .fetch_all(db)
        .await
}

/// Usage of one repo (or group), time bucket, model and price condition.
#[derive(sqlx::FromRow)]
pub struct UsageRow {
    pub repo: String,
    pub day: DateTime<Utc>,
    pub model: String,
    pub subagent: bool,
    fast: bool,
    over_100k: bool,
    input: i64,
    cache_read: i64,
    cache_write_5m: i64,
    cache_write_1h: i64,
    output: i64,
}

impl UsageRow {
    pub fn cost(&self) -> f64 {
        pricing::cost(
            &self.model,
            self.fast,
            self.over_100k,
            &Tokens {
                input: self.input,
                cache_read: self.cache_read,
                cache_write_5m: self.cache_write_5m,
                cache_write_1h: self.cache_write_1h,
                output: self.output,
            },
        )
    }

    /// Cache reads are left out, like in every `total_tokens` of this API.
    pub fn total_tokens(&self) -> i64 {
        self.input + self.output + self.cache_write_5m + self.cache_write_1h
    }
}

/// `unit` and `tz` shape `day`; `repo` limits to one repo or group.
pub async fn fetch(
    db: &PgPool,
    user_id: uuid::Uuid,
    cutoff: Option<DateTime<Utc>>,
    unit: &str,
    tz: &str,
    repo: Option<&str>,
) -> Result<Vec<UsageRow>, sqlx::Error> {
    sqlx::query_as(USAGE_SQL)
        .bind(user_id)
        .bind(cutoff)
        .bind(unit)
        .bind(tz)
        .bind(repo)
        .fetch_all(db)
        .await
}

/// Cost per key in USD, rounded to cents.
pub fn cost_by<K: Hash + Eq>(rows: &[UsageRow], key: impl Fn(&UsageRow) -> K) -> HashMap<K, f64> {
    let mut out: HashMap<K, f64> = HashMap::new();
    for r in rows {
        *out.entry(key(r)).or_default() += r.cost();
    }
    out.values_mut().for_each(|v| *v = pricing::round_cents(*v));
    out
}

pub fn total_cost<'a>(rows: impl IntoIterator<Item = &'a UsageRow>) -> f64 {
    pricing::round_cents(rows.into_iter().map(UsageRow::cost).sum())
}

/// Tokens used by subagents, per repo or group.
pub fn subagent_tokens_by_repo(rows: &[UsageRow]) -> HashMap<String, i64> {
    let mut out: HashMap<String, i64> = HashMap::new();
    for r in rows.iter().filter(|r| r.subagent) {
        *out.entry(r.repo.clone()).or_default() += r.total_tokens();
    }
    out
}
