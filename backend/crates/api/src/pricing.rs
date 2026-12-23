//! API list prices per model version.
//!
//! Source: <https://platform.claude.com/docs/en/about-claude/pricing>, read on
//! `PRICES_AS_OF`. To update: read that page, change the rows, change the date.

/// The day the table below was compared with the official price list.
pub const PRICES_AS_OF: &str = "2026-12-23";

/// One row of the price list, USD per million tokens.
struct Listed {
    family: &'static str,
    version: (u32, u32),
    input: f64,
    output: f64,
    cache_read: f64,
    /// Factor on every price in fast mode (1 = not offered).
    fast: f64,
    /// Factor on every price for a prompt over 100k tokens (1 = same price).
    over_100k: f64,
}

const fn row(
    family: &'static str,
    version: (u32, u32),
    input: f64,
    output: f64,
    cache_read: f64,
) -> Listed {
    Listed {
        family,
        version,
        input,
        output,
        cache_read,
        fast: 1.0,
        over_100k: 1.0,
    }
}

const fn with_fast(mut l: Listed) -> Listed {
    l.fast = 2.0;
    l
}

/// Newest version first within a family: the first row of a family prices its
/// unknown versions, and the first row of all prices an unknown family.
const PRICES: &[Listed] = &[
    with_fast(row("opus", (5, 6), 4.0, 20.0, 0.20)),
    with_fast(row("opus", (5, 5), 4.0, 20.0, 0.20)),
    with_fast(row("opus", (5, 0), 5.0, 25.0, 0.50)),
    row("opus", (4, 8), 5.0, 25.0, 0.50),
    row("opus", (4, 7), 5.0, 25.0, 0.50),
    row("opus", (4, 6), 5.0, 25.0, 0.50),
    row("opus", (4, 5), 5.0, 25.0, 0.50),
    row("opus", (4, 1), 15.0, 75.0, 1.50),
    row("opus", (4, 0), 15.0, 75.0, 1.50),
    row("sonnet", (5, 6), 2.0, 10.0, 0.10),
    row("sonnet", (5, 5), 2.0, 10.0, 0.10),
    row("sonnet", (5, 0), 2.0, 10.0, 0.20),
    row("sonnet", (4, 6), 3.0, 15.0, 0.30),
    row("sonnet", (4, 5), 3.0, 15.0, 0.30),
    row("sonnet", (4, 0), 3.0, 15.0, 0.30),
    Listed {
        over_100k: 5.0,
        ..row("haiku", (5, 5), 0.10, 0.50, 0.01)
    },
    row("haiku", (4, 5), 1.0, 5.0, 0.10),
    with_fast(row("fable", (5, 2), 8.0, 40.0, 0.20)),
    row("fable", (5, 1), 10.0, 50.0, 0.25),
    row("fable", (5, 0), 10.0, 50.0, 1.0),
    with_fast(row("mythos", (5, 2), 8.0, 40.0, 0.20)),
    row("mythos", (5, 1), 10.0, 50.0, 0.25),
    row("mythos", (5, 0), 10.0, 50.0, 1.0),
];

/// Cache writes cost the same multiple of the input price for every model.
const CACHE_WRITE_5M: f64 = 1.25;
const CACHE_WRITE_1H: f64 = 2.0;

/// Tokens of one model under one set of price conditions.
#[derive(Debug, Clone, Copy, Default)]
pub struct Tokens {
    pub input: i64,
    pub cache_read: i64,
    pub cache_write_5m: i64,
    pub cache_write_1h: i64,
    pub output: i64,
}

/// Family and version of a model id, e.g. `claude-opus-4-1-20250805` → opus 4.1,
/// `us.anthropic.claude-sonnet-5-v1:0` → sonnet 5.0. No version: `None`.
fn parse_model(model: &str) -> (Option<&'static str>, Option<(u32, u32)>) {
    let lower = model.to_ascii_lowercase();
    let mut parts = lower.split(|c: char| !c.is_ascii_alphanumeric());
    let family = parts.by_ref().find_map(|part| {
        PRICES
            .iter()
            .map(|l| l.family)
            .find(|family| *family == part)
    });
    // One or two digits are a version number, eight are the snapshot date.
    let mut numbers = parts.map_while(|n| n.parse::<u32>().ok().filter(|_| n.len() <= 2));
    let version = numbers
        .next()
        .map(|major| (major, numbers.next().unwrap_or(0)));
    (family, version)
}

/// The price row for a model, and whether the list names exactly this version.
/// Fallback: the newest listed version of the same family, else the newest Opus.
/// Ids of the form `claude-3-5-haiku` are older than the list: the oldest listed
/// version of their family is closer than the newest.
fn find(model: &str) -> (&'static Listed, bool) {
    let (family, version) = parse_model(model);
    let mut same_family = PRICES.iter().filter(|l| Some(l.family) == family);
    if let Some(exact) = same_family.clone().find(|l| Some(l.version) == version) {
        return (exact, true);
    }
    let retired = model.to_ascii_lowercase().contains("claude-3-");
    let nearest = if retired {
        same_family.next_back()
    } else {
        same_family.next()
    };
    (nearest.unwrap_or(&PRICES[0]), false)
}

/// False when the model is priced by the fallback in `find`.
pub fn is_listed(model: &str) -> bool {
    find(model).1
}

/// API-equivalent cost in USD (not rounded: sum first, then `round_cents`).
pub fn cost(model: &str, fast: bool, over_100k: bool, t: &Tokens) -> f64 {
    let (p, _) = find(model);
    let usd = t.input as f64 * p.input
        + t.output as f64 * p.output
        + t.cache_read as f64 * p.cache_read
        + t.cache_write_5m as f64 * p.input * CACHE_WRITE_5M
        + t.cache_write_1h as f64 * p.input * CACHE_WRITE_1H;
    let fast = if fast { p.fast } else { 1.0 };
    let long = if over_100k { p.over_100k } else { 1.0 };
    usd * fast * long / 1_000_000.0
}

pub fn round_cents(usd: f64) -> f64 {
    (usd * 100.0).round() / 100.0
}

#[cfg(test)]
mod tests {
    use super::*;

    const M: i64 = 1_000_000;

    /// [input, 5m write, 1h write, cache read, output] per million tokens.
    fn prices(model: &str, fast: bool, over_100k: bool) -> [f64; 5] {
        let one = |t: Tokens| (cost(model, fast, over_100k, &t) * 1e6).round() / 1e6;
        let z = Tokens::default();
        [
            one(Tokens { input: M, ..z }),
            one(Tokens {
                cache_write_5m: M,
                ..z
            }),
            one(Tokens {
                cache_write_1h: M,
                ..z
            }),
            one(Tokens { cache_read: M, ..z }),
            one(Tokens { output: M, ..z }),
        ]
    }

    #[test]
    fn prices_follow_the_model_version() {
        // Columns as on the official page.
        for (model, want) in [
            ("claude-fable-5-2", [8.0, 10.0, 16.0, 0.2, 40.0]),
            ("claude-mythos-5-2", [8.0, 10.0, 16.0, 0.2, 40.0]),
            ("claude-fable-5-1", [10.0, 12.5, 20.0, 0.25, 50.0]),
            ("claude-fable-5", [10.0, 12.5, 20.0, 1.0, 50.0]),
            ("claude-opus-5-6", [4.0, 5.0, 8.0, 0.2, 20.0]),
            ("claude-opus-5-5", [4.0, 5.0, 8.0, 0.2, 20.0]),
            ("claude-opus-5", [5.0, 6.25, 10.0, 0.5, 25.0]),
            ("claude-opus-4-8", [5.0, 6.25, 10.0, 0.5, 25.0]),
            ("claude-opus-4-1-20250805", [15.0, 18.75, 30.0, 1.5, 75.0]),
            ("claude-opus-4-20250514", [15.0, 18.75, 30.0, 1.5, 75.0]),
            ("claude-sonnet-5-6", [2.0, 2.5, 4.0, 0.1, 10.0]),
            ("claude-sonnet-5-5", [2.0, 2.5, 4.0, 0.1, 10.0]),
            ("claude-sonnet-5", [2.0, 2.5, 4.0, 0.2, 10.0]),
            ("claude-sonnet-4-6", [3.0, 3.75, 6.0, 0.3, 15.0]),
            ("claude-haiku-5-5", [0.1, 0.125, 0.2, 0.01, 0.5]),
            ("claude-haiku-4-5-20251001", [1.0, 1.25, 2.0, 0.1, 5.0]),
        ] {
            assert_eq!(prices(model, false, false), want, "{model}");
            assert!(is_listed(model), "{model}");
        }
    }

    #[test]
    fn fast_mode_and_long_prompts_cost_more_only_where_listed() {
        for model in ["claude-opus-5-6", "claude-opus-5-5"] {
            assert_eq!(
                prices(model, true, true),
                [8.0, 10.0, 16.0, 0.4, 40.0],
                "{model}"
            );
        }
        assert_eq!(
            prices("claude-haiku-5-5", false, true),
            [0.5, 0.625, 1.0, 0.05, 2.5]
        );
        for model in ["claude-sonnet-5-6", "claude-sonnet-5-5"] {
            assert_eq!(
                prices(model, true, true),
                prices(model, false, false),
                "{model}"
            );
        }
    }

    #[test]
    fn model_ids_of_other_platforms_are_recognised() {
        for id in [
            "us.anthropic.claude-opus-4-1-20250805-v1:0",
            "claude-opus-4-1@20250805",
            "anthropic/claude-opus-4.1",
            "Claude-Opus-4-1[1m]",
        ] {
            assert_eq!(parse_model(id), (Some("opus"), Some((4, 1))), "{id}");
        }
    }

    #[test]
    fn an_unknown_model_uses_the_fallback_and_says_so() {
        for (model, like) in [
            ("claude-sonnet-9-1", "claude-sonnet-5-6"),
            ("opus", "claude-opus-5-6"),
            ("claude-3-5-haiku-20241022", "claude-haiku-4-5"),
            ("claude-3-7-sonnet-20250219", "claude-sonnet-4-0"),
            ("unknown", "claude-opus-5-6"),
            ("", "claude-opus-5-6"),
        ] {
            // The row, not only its prices: two versions can cost the same.
            assert_eq!(find(model).0.version, find(like).0.version, "{model}");
            assert_eq!(prices(model, false, false), prices(like, false, false));
            assert!(!is_listed(model), "{model}");
        }
    }

    #[test]
    fn rounds_to_cents() {
        assert_eq!(round_cents(1.005_1), 1.01);
        assert_eq!(round_cents(0.0), 0.0);
    }
}
