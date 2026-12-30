//! `tokenmoth status` (#398): says whether tracking works, and what to do when not.
//!
//! Changes nothing and sends no usage. The only request asks the server of the installed
//! hook whether it accepts the key.

use crate::{
    binary_version, credentials_path, hook_binary, key_hint, load_settings, pick_key, reported,
    settings_path, tokenmoth_hook_commands, version_older, DEFAULT_API, EVENTS,
};
use serde_json::Value;
use std::path::Path;
use std::time::{Duration, SystemTime};

const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Prints one line per check and counts what is broken.
#[derive(Default)]
struct Report {
    problems: usize,
}

impl Report {
    fn ok(&self, text: &str) {
        println!("✓ {text}");
    }
    /// Worth knowing, but new sessions are tracked.
    fn note(&self, text: &str, fix: &str) {
        println!("⚠ {text}\n  → {fix}");
    }
    fn problem(&mut self, text: &str, fix: &str) {
        self.problems += 1;
        println!("✗ {text}\n  → {fix}");
    }
}

pub fn cmd_status(local: bool) -> anyhow::Result<()> {
    println!("tokenmoth {VERSION}");
    let mut report = Report::default();
    let hooks = check_hooks(&mut report, local)?;
    let api_url = hooks.iter().find_map(|c| hook_api_url(c)).unwrap_or_else(|| DEFAULT_API.to_string());
    if let Some(key) = check_key(&mut report, &api_url, local) {
        check_server(&mut report, &api_url, &key, local);
        check_reports(&report, &api_url, &key);
    }
    match report.problems {
        0 => Ok(()),
        1 => anyhow::bail!("1 problem found"),
        n => anyhow::bail!("{n} problems found"),
    }
}

/// How the user runs this program: npx puts no `tokenmoth` on the PATH.
fn cli(args: &str) -> String {
    let npx = std::env::current_exe().is_ok_and(|p| p.components().any(|c| c.as_os_str() == "_npx"));
    format!("{} {args}", if npx { "npx -y tokenmoth@latest" } else { "tokenmoth" })
}

/// `setup` for the same server, so that following the advice does not move the hooks.
fn setup(api_url: &str, local: bool) -> String {
    let server = if api_url == DEFAULT_API { String::new() } else { format!(" --api-url {api_url}") };
    cli(&format!("setup{}{server}", if local { " --local" } else { "" }))
}

/// Only the settings that were asked for. A project's file can come with a cloned repo:
/// its hook must not decide which program runs here and which server gets the key.
fn check_hooks(report: &mut Report, local: bool) -> anyhow::Result<Vec<String>> {
    let path = settings_path(local)?;
    let shown = path.display();
    let root = match load_settings(&path) {
        Ok(root) => root,
        Err(e) => {
            report.problem(&e.to_string(), "correct the file; Claude Code cannot read it either");
            return Ok(Vec::new());
        }
    };
    let commands = tokenmoth_hook_commands(&root);
    let api_url = commands.iter().find_map(|c| hook_api_url(c)).unwrap_or_else(|| DEFAULT_API.to_string());
    let fix = format!("run: {}", setup(&api_url, local));
    if commands.is_empty() {
        let project = !local
            && load_settings(&settings_path(true)?).is_ok_and(|r| !tokenmoth_hook_commands(&r).is_empty());
        if project {
            let there = format!("this project has its own hook. Check it with: {}", cli("status --local"));
            report.problem(&format!("no hook in {shown}"), &there);
        } else {
            report.problem(&format!("no hook in {shown}"), &fix);
        }
        return Ok(commands);
    }
    if root.get("disableAllHooks").and_then(Value::as_bool) == Some(true) {
        report.problem(&format!("Claude Code runs no hooks: \"disableAllHooks\" is on in {shown}"), "remove that line");
    }
    let missing: Vec<&str> = EVENTS.into_iter().filter(|ev| !has_hook(&root, ev)).collect();
    if missing.is_empty() {
        report.ok(&format!("hooks installed ({}) in {shown}", EVENTS.join(" + ")));
    } else {
        report.problem(&format!("the {} hook is missing in {shown}", missing.join(" + ")), &fix);
    }

    let mut binaries: Vec<String> = commands.iter().filter_map(|c| hook_binary(c)).collect();
    binaries.dedup();
    for bin in binaries {
        let me = std::env::current_exe().is_ok_and(|exe| exe == Path::new(&bin));
        let version = if me { Some(VERSION.to_string()) } else { binary_version(Path::new(&bin)) };
        match version {
            None => report.problem(&format!("the hooks run {bin}, which does not start"), &fix),
            Some(v) if version_older(&v, VERSION) => {
                report.note(&format!("the hooks run {bin}, an older version ({v})"), &fix)
            }
            Some(v) => report.ok(&format!("the hooks run {bin} ({v})")),
        }
    }
    Ok(commands)
}

fn has_hook(root: &Value, event: &str) -> bool {
    let only = serde_json::json!({ "hooks": { event: root["hooks"][event] } });
    !tokenmoth_hook_commands(&only).is_empty()
}

/// The server in a hook command that `setup` wrote.
fn hook_api_url(command: &str) -> Option<String> {
    let mut words = command.split_whitespace().map(|w| w.trim_matches(['\'', '"']));
    while let Some(word) = words.next() {
        let url = match word.strip_prefix("--api-url") {
            Some("") => words.next()?,
            Some(rest) => rest.strip_prefix('=')?,
            None => continue,
        };
        return Some(url.trim_matches(['\'', '"']).to_string());
    }
    None
}

/// The key a report would use, in the same order: environment, then the saved one.
fn check_key(report: &mut Report, api_url: &str, local: bool) -> Option<String> {
    let env = std::env::var("TOKENMOTH_API_KEY").ok();
    let file = credentials_path();
    let saved = file.as_deref().and_then(|p| std::fs::read_to_string(p).ok());
    let from = match (pick_key(None, env.as_deref(), None), file) {
        (Some(_), _) => "TOKENMOTH_API_KEY".to_string(),
        (None, Some(p)) => p.display().to_string(),
        (None, None) => "nowhere".to_string(),
    };
    let key = pick_key(None, env.as_deref(), saved.as_deref());
    match &key {
        Some(k) => report.ok(&format!("API key {} from {from}", key_hint(k))),
        None => report.problem(
            "no API key saved",
            &format!("create one in the dashboard under Settings, then run: {}", setup(api_url, local)),
        ),
    }
    key
}

fn check_server(report: &mut Report, api_url: &str, key: &str, local: bool) {
    // A read-only request that every key may make.
    let url = format!("{}/v1/repo-groups", api_url.trim_end_matches('/'));
    let answer = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .and_then(|c| c.get(url).bearer_auth(key).send());
    match answer.map(|r| r.status()) {
        Ok(s) if s.is_success() => report.ok(&format!("{api_url} accepts the key")),
        Ok(s) if matches!(s.as_u16(), 401 | 403) => report.problem(
            &format!("{api_url} does not accept the key; it may be revoked"),
            &format!("create a new one in the dashboard under Settings, then run: {}", setup(api_url, local)),
        ),
        Ok(s) if s.as_u16() == 429 => {
            report.note(&format!("{api_url} got too many requests"), "try again in a minute")
        }
        Ok(s) if s.is_server_error() => report.problem(
            &format!("{api_url} has a problem ({})", s.as_u16()),
            "try again later; sessions are kept and sent then",
        ),
        Ok(s) => report.problem(
            &format!("{api_url} is no TokenMoth server ({})", s.as_u16()),
            &format!("run setup with the right one: {}", cli("setup --api-url <server>")),
        ),
        Err(_) => report.problem(
            &format!("no answer from {api_url}"),
            "check your connection; sessions are kept and sent later",
        ),
    }
}

fn check_reports(report: &Report, api_url: &str, key: &str) {
    match reported::last_success(api_url, key) {
        Some(at) => report.ok(&format!("last report sent {}", ago(at))),
        None => println!("  no report sent yet with this key: send Claude Code a message, then check again"),
    }
    let (own, other) = reported::dir().map_or((0, 0), |d| reported::count_waiting(&d, api_url, key));
    if own > 0 {
        println!("  {own} session(s) wait to be sent; a later session sends them");
    }
    if other > 0 {
        report.note(
            &format!("{other} session(s) wait for another API key"),
            &format!("to send your sessions with this key, run: {}", cli(&format!("backfill --api-url {api_url}"))),
        );
    }
}

fn ago(at: SystemTime) -> String {
    let minutes = SystemTime::now().duration_since(at).unwrap_or_default().as_secs() / 60;
    let (n, unit) = match minutes {
        0 => return "less than a minute ago".to_string(),
        1..=59 => (minutes, "minute"),
        60..=1439 => (minutes / 60, "hour"),
        _ => (minutes / 1440, "day"),
    };
    format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_server_is_read_from_the_hook_command() {
        let url = |c: &str| hook_api_url(c);
        let own = Some("http://localhost:8080".to_string());
        assert_eq!(url("/b/tokenmoth report --api-url http://localhost:8080 --detach"), own);
        assert_eq!(url("'/my b/tokenmoth' report --api-url 'http://localhost:8080' --detach"), own);
        assert_eq!(url("tokenmoth report --api-url=http://localhost:8080"), own);
        assert_eq!(url("tokenmoth report --detach"), None);
    }

    #[test]
    fn ago_reads_like_a_sentence() {
        let at = |secs| ago(SystemTime::now() - Duration::from_secs(secs));
        assert_eq!(at(5), "less than a minute ago");
        assert_eq!(at(60), "1 minute ago");
        assert_eq!(at(3 * 3600 + 5), "3 hours ago");
        assert_eq!(at(49 * 3600), "2 days ago");
    }
}
