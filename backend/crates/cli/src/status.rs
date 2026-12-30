//! `tokenmoth status` (#398): says whether tracking works, and what to do when not.
//!
//! Changes nothing and sends no usage. The only request asks the server of the installed
//! hook whether it accepts the key. Without a hook the server is unknown, so the key goes
//! nowhere.

use crate::{
    binary_version, credentials_path, has_inline_key, hook_binary, key_hint, load_settings,
    pick_key, reported, settings_path, shell_quote, tokenmoth_hook_commands, tokenmoth_on_path,
    version_older, RepoGroup, DEFAULT_API, EVENTS,
};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

const VERSION: &str = env!("CARGO_PKG_VERSION");
/// The last release that kept no notes and no time of its last report.
const LAST_WITHOUT_RECORD: &str = "0.2.0";

/// Prints one line per check and counts what is broken.
#[derive(Default)]
struct Report {
    problems: usize,
}

impl Report {
    fn ok(&self, text: &str) {
        println!("✓ {}", clean(text));
    }
    /// Worth knowing, but new sessions are tracked.
    fn note(&self, text: &str, fix: &str) {
        println!("⚠ {}\n  → {}", clean(text), clean(fix));
    }
    fn problem(&mut self, text: &str, fix: &str) {
        self.problems += 1;
        println!("✗ {}\n  → {}", clean(text), clean(fix));
    }
}

/// Text from a settings file must not add lines or escape codes to the output.
fn clean(text: &str) -> String {
    text.replace(char::is_control, "?")
}

/// What the installed hooks say.
struct Hooks {
    api_url: String,
    /// What to do after `setup`, when it writes to another file than Claude Code reads.
    then: String,
    /// They run a version that may keep no record of its reports (before #397).
    outdated: bool,
}

pub fn cmd_status(local: bool) -> anyhow::Result<()> {
    println!("tokenmoth {VERSION}");
    let mut report = Report::default();
    let hooks = check_hooks(&mut report, local)?;
    let key = check_key(&mut report, hooks.as_ref().map(|h| h.api_url.as_str()), local);
    match (&hooks, &key) {
        (Some(hooks), Some(key)) => {
            check_server(&mut report, hooks, key, local);
            check_reports(&report, hooks, key);
        }
        (None, Some(_)) => println!("  key and server not checked: only the hook knows the server"),
        _ => {}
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
fn setup(api_url: Option<&str>, local: bool) -> String {
    let local = if local { " --local" } else { "" };
    match api_url {
        Some(DEFAULT_API) => cli(&format!("setup{local}")),
        Some(url) => cli(&format!("setup{local} --api-url {}", shell_quote(url))),
        None => cli(&format!("setup{local}")) + "  (your own server: add --api-url <server>)",
    }
}

fn setup_for_another_server(local: bool) -> String {
    cli(&format!("setup{} --api-url <server>", if local { " --local" } else { "" }))
}

/// The user settings Claude Code reads. `setup` always writes to ~/.claude (#406).
fn claude_settings(local: bool) -> anyhow::Result<(PathBuf, bool)> {
    let usual = settings_path(local)?;
    let moved = std::env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|d| !local && !d.is_empty())
        .map(|d| Path::new(&d).join("settings.json"))
        .filter(|p| *p != usual);
    Ok(match moved {
        Some(path) => (path, true),
        None => (usual, false),
    })
}

/// Only the settings that were asked for. A project's file can come with a cloned repo:
/// its hook must not decide which program runs here and which server gets the key.
fn check_hooks(report: &mut Report, local: bool) -> anyhow::Result<Option<Hooks>> {
    let (path, moved) = claude_settings(local)?;
    let shown = path.display();
    let usual = settings_path(local)?;
    let then = if moved {
        format!("; then copy \"hooks\" from {} to {shown}, because CLAUDE_CONFIG_DIR is set", usual.display())
    } else {
        String::new()
    };
    let project = settings_path(true)?;
    // Any of these files can turn hooks off. Reading them runs nothing. In the home folder
    // the user's and the project's are the same file.
    let mut seen = Vec::new();
    for file in [&claude_settings(false)?.0, &project, &project.with_file_name("settings.local.json")] {
        let real = std::fs::canonicalize(file).ok();
        if real.is_some() && seen.contains(&real) {
            continue;
        }
        seen.push(real);
        let off = load_settings(file).is_ok_and(|r| r["disableAllHooks"] == Value::Bool(true));
        if off {
            report.problem(
                &format!("Claude Code runs no hooks here: \"disableAllHooks\" is on in {}", file.display()),
                "remove that line",
            );
        }
    }
    let root = match load_settings(&path) {
        Ok(root) => root,
        Err(e) => {
            report.problem(&e.to_string(), "correct the file; Claude Code cannot read it either");
            return Ok(None);
        }
    };
    let commands = tokenmoth_hook_commands(&root);
    if commands.is_empty() {
        let what = format!("no hook in {shown}");
        let copied = moved && load_settings(&usual).is_ok_and(|r| !tokenmoth_hook_commands(&r).is_empty());
        if copied {
            // Not `setup`: without its server it would move these hooks to the public one.
            let from = usual.display();
            report.problem(&what, &format!("CLAUDE_CONFIG_DIR is set: copy \"hooks\" from {from} to this file"));
        } else {
            report.problem(&what, &format!("run: {}{then}", setup(None, local)));
        }
        if !local {
            describe_project_hook(&project);
        }
        return Ok(None);
    }
    // A hook without `--api-url` reports to the default server.
    let mut servers: Vec<String> =
        commands.iter().map(|c| hook_api_url(c).unwrap_or_else(|| DEFAULT_API.to_string())).collect();
    servers.dedup();
    let api_url = servers[0].clone();
    if servers.len() > 1 {
        report.problem(
            &format!("the hooks report to different servers: {}", servers.join(", ")),
            &format!("run setup with the right one: {}{then}", setup_for_another_server(local)),
        );
    }
    let fix = format!("run: {}{then}", setup(Some(&api_url), local));
    let missing: Vec<&str> = EVENTS.into_iter().filter(|ev| !has_hook(&root, ev)).collect();
    if missing.is_empty() {
        report.ok(&format!("hooks installed ({}) in {shown}", EVENTS.join(" + ")));
    } else {
        report.problem(&format!("the {} hook is missing in {shown}", missing.join(" + ")), &fix);
    }
    if commands.iter().any(|c| has_inline_key(c)) {
        report.problem("the hooks use an API key of their own, written in the settings file", &fix);
    }

    let mut binaries: Vec<String> = commands.iter().filter_map(|c| hook_binary(c)).collect();
    binaries.sort();
    binaries.dedup();
    let mut outdated = false;
    for bin in binaries {
        match hook_version(&bin) {
            None if is_bare(&bin) && cfg!(windows) => {
                report.problem(&format!("the hooks run {bin}, but there is no tokenmoth.exe on PATH"), &fix)
            }
            None => report.problem(&format!("the hooks run {bin}, which does not start"), &fix),
            Some(v) if version_older(&v, VERSION) => {
                outdated |= keeps_no_record(&v);
                report.note(&format!("the hooks run {bin}, an older version ({v})"), &fix);
            }
            Some(v) => report.ok(&format!("the hooks run {bin} ({v})")),
        }
    }
    Ok(Some(Hooks { api_url, then, outdated }))
}

/// Says what a project's hook would do, so that the user can tell whether it is theirs.
fn describe_project_hook(project: &Path) {
    let commands = load_settings(project).map(|r| tokenmoth_hook_commands(&r)).unwrap_or_default();
    let Some(command) = commands.first() else { return };
    let bin = hook_binary(command).unwrap_or_else(|| "an unknown program".to_string());
    let server = hook_api_url(command).unwrap_or_else(|| DEFAULT_API.to_string());
    println!("  this project has a hook of its own. It runs {} and reports to {}", clean(&bin), clean(&server));
    println!("  only if you installed it yourself with `setup --local`, check it with: {}", cli("status --local"));
}

fn keeps_no_record(version: &str) -> bool {
    !version_older(LAST_WITHOUT_RECORD, version)
}

fn is_bare(bin: &str) -> bool {
    Path::new(bin).components().count() == 1
}

/// None when the program does not start.
fn hook_version(bin: &str) -> Option<String> {
    let me = std::env::current_exe().ok()?;
    let mut path = PathBuf::from(bin);
    if is_bare(bin) {
        // Windows would also look beside this program, where the hook's shell does not.
        path = tokenmoth_on_path(&me, &std::env::var_os("PATH")?).into_iter().next()?.0;
    }
    if path == me {
        return Some(VERSION.to_string());
    }
    binary_version(&path)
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
fn check_key(report: &mut Report, api_url: Option<&str>, local: bool) -> Option<Key> {
    let env = std::env::var("TOKENMOTH_API_KEY").ok();
    if let Some(value) = pick_key(None, env.as_deref(), None) {
        report.ok(&format!("API key {} from TOKENMOTH_API_KEY", key_hint(&value)));
        return Some(Key { value, from_env: true });
    }
    let file = credentials_path()?;
    let saved = std::fs::read_to_string(&file).ok();
    let Some(value) = pick_key(None, None, saved.as_deref()) else {
        report.problem(
            "no API key saved",
            &format!("create one in the dashboard under Settings, then run: {}", setup(api_url, local)),
        );
        return None;
    };
    report.ok(&format!("API key {} from {}", key_hint(&value), file.display()));
    Some(Key { value, from_env: false })
}

struct Key {
    value: String,
    from_env: bool,
}

/// What the server says about the key.
#[derive(Debug, PartialEq)]
enum Answer {
    Accepted,
    Rejected,
    TooMany,
    /// A server error.
    Broken(u16),
    /// Something else answers there, or the address is none.
    WrongServer,
    NoAnswer,
}

/// A read-only request that every key may make. Follows no redirect and reads the body:
/// the dashboard and other sites answer unknown paths with a page.
fn ask(api_url: &str, key: &str) -> Answer {
    let url = format!("{}/v1/repo-groups", api_url.trim_end_matches('/'));
    let send = |seconds| {
        reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(seconds))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .and_then(|c| c.get(&url).bearer_auth(key).send())
    };
    let mut answer = send(10);
    if answer.as_ref().is_err_and(|e| e.is_timeout()) {
        println!("  waiting for {api_url}: a server that was idle can need a minute to start");
        answer = send(60);
    }
    let response = match answer {
        Ok(r) => r,
        Err(e) if e.is_builder() => return Answer::WrongServer,
        Err(_) => return Answer::NoAnswer,
    };
    match response.status().as_u16() {
        200..=299 => match response.json::<Vec<RepoGroup>>() {
            Ok(_) => Answer::Accepted,
            Err(e) if e.is_timeout() => Answer::NoAnswer,
            Err(_) => Answer::WrongServer,
        },
        401 | 403 => Answer::Rejected,
        429 => Answer::TooMany,
        s if s >= 500 => Answer::Broken(s),
        _ => Answer::WrongServer,
    }
}

fn check_server(report: &mut Report, hooks: &Hooks, key: &Key, local: bool) {
    let api_url = hooks.api_url.as_str();
    // Older versions drop a report that fails.
    let kept = if hooks.outdated { "" } else { "; sessions are kept and sent later" };
    match ask(api_url, &key.value) {
        Answer::Accepted => report.ok(&format!("{api_url} accepts the key")),
        Answer::Rejected => {
            // `setup` takes the variable before it asks.
            let first = if key.from_env { "change or remove TOKENMOTH_API_KEY, " } else { "" };
            report.problem(
                &format!("{api_url} does not accept the key; it may be revoked"),
                &format!(
                    "create a new one in the dashboard under Settings, {first}then run: {}",
                    setup(Some(api_url), local)
                ),
            )
        }
        Answer::TooMany => report.note(&format!("{api_url} got too many requests"), "try again in a minute"),
        Answer::Broken(s) => {
            report.problem(&format!("{api_url} has a problem ({s})"), &format!("try again later{kept}"))
        }
        Answer::WrongServer => report.problem(
            &format!("{api_url} is no TokenMoth server"),
            &format!("run setup with the address of the API: {}{}", setup_for_another_server(local), hooks.then),
        ),
        Answer::NoAnswer => {
            report.problem(&format!("no answer from {api_url}"), &format!("check your connection, and the address if it is your own server{kept}"))
        }
    }
}

fn check_reports(report: &Report, hooks: &Hooks, key: &Key) {
    let api_url = hooks.api_url.as_str();
    match reported::last_success(api_url, &key.value) {
        Some(at) => report.ok(&format!("last report sent {}", ago(at))),
        None => println!("  {}", no_report(hooks.outdated)),
    }
    let (own, other) = reported::dir().map_or((0, 0), |d| reported::count_waiting(&d, api_url, &key.value));
    if own > 0 {
        println!("  {own} session(s) wait to be sent; a later session sends them");
    }
    if other > 0 {
        let backfill = cli(&format!("backfill --api-url {}", shell_quote(api_url)));
        report.note(
            &format!("{other} session(s) wait for another API key"),
            &format!("to send your sessions with this key, run: {backfill}"),
        );
    }
}

fn no_report(outdated: bool) -> &'static str {
    if outdated {
        "last report unknown: the older version does not record it. Run setup as shown above"
    } else {
        "no report sent yet with this key: send Claude Code a message, then check again"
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
    fn an_older_hook_is_not_said_to_have_sent_nothing() {
        assert!(keeps_no_record("0.1.9") && keeps_no_record("0.2.0"));
        assert!(!keeps_no_record("0.2.1") && !keeps_no_record("0.3.0"));
        assert!(no_report(true).contains("unknown"));
        assert!(no_report(false).contains("no report sent yet"));
    }

    #[test]
    fn a_command_to_paste_quotes_the_server() {
        assert!(setup(Some("http://x/$(id);y"), false).ends_with("--api-url 'http://x/$(id);y'"));
        assert!(setup(Some(DEFAULT_API), true).ends_with("setup --local"));
        assert!(setup(None, false).contains("--api-url <server>"));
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
