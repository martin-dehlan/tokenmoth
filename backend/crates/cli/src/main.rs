//! tokenmoth-cli — installs the Claude Code hook and reports session token usage.
//!
//! Subcommands:
//!   * `tokenmoth setup` (asks for the key; `--key` / `TOKENMOTH_API_KEY` for scripts) — stores it in ~/.tokenmoth/credentials
//!     (mode 0600) and deep-merges a SessionEnd hook into ~/.claude/settings.json
//!     (or ./.claude with --local), preserving every existing setting. The installed
//!     hook runs `report --detach` with NO key in argv — argv is visible in `ps`
//!     and settings.json is often world-readable (audit fix).
//!   * `tokenmoth uninstall`           — removes only tokenmoth's hook entry.
//!   * `tokenmoth report`              — invoked BY the hook. Resolves the API key
//!     (--key flag → TOKENMOTH_API_KEY env → ~/.tokenmoth/credentials), reads the hook JSON
//!     from stdin, aggregates per-message `usage` from the session transcript
//!     (the hook payload itself carries no token counts — audit finding 1),
//!     derives the git repo name, and POSTs the aggregate. With `--detach` it
//!     re-spawns itself in the background and returns instantly so SessionEnd
//!     never blocks (audit finding 2).
//!   * `tokenmoth status`              — says whether tracking works (status.rs).
//!   * `tokenmoth limits on|off`       — opt-in: the weekly limit per repo (limits.rs).

mod limits;
mod reported;
mod status;

use clap::{Parser, Subcommand};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

const DEFAULT_API: &str = "https://api.tokenmoth.com";

/// Hook events we register the reporter under:
///   * `Stop`       — after every assistant response → near-live per-turn updates.
///   * `SessionEnd` — once at close → guaranteed final flush (e.g. on /clear, exit).
/// Both run the same idempotent report (full-transcript sum + upsert), so firing
/// many times never double-counts.
const EVENTS: [&str; 2] = ["Stop", "SessionEnd"];

#[derive(Parser)]
#[command(name = "tokenmoth", version, about = "tokenmoth: Claude Code token & cost tracker")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Install the SessionEnd hook into Claude Code settings.
    Setup {
        /// API key. Leave it out to paste it when asked (keeps it out of shell
        /// history); falls back to $TOKENMOTH_API_KEY, then the saved key.
        #[arg(long)]
        key: Option<String>,
        #[arg(long, default_value = DEFAULT_API)]
        api_url: String,
        /// Install into ./.claude/settings.json instead of ~/.claude.
        #[arg(long)]
        local: bool,
    },
    /// Remove tokenmoth's SessionEnd hook (leaves all other settings untouched).
    Uninstall {
        #[arg(long)]
        local: bool,
    },
    /// Say whether tracking works, and what to do when it does not. Changes nothing.
    Status {
        /// Check the hook in ./.claude/settings.json instead of ~/.claude.
        #[arg(long)]
        local: bool,
    },
    /// Invoked by the Claude Code hook: parse transcript + POST usage. Never errors out the session.
    Report {
        /// Optional (kept for compatibility). Resolution order: this flag →
        /// TOKENMOTH_API_KEY env var → ~/.tokenmoth/credentials.
        #[arg(long)]
        key: Option<String>,
        #[arg(long, default_value = DEFAULT_API)]
        api_url: String,
        /// Re-spawn in the background and return immediately (used by the installed hook).
        #[arg(long)]
        detach: bool,
        /// Print the exact payload for the most recent session instead of sending it.
        /// Needs no key, reads no stdin, makes no network call.
        #[arg(long)]
        dry_run: bool,
    },
    /// One-time: re-ingest every local transcript so historical sessions gain the
    /// plugin overhead breakdown. Idempotent (upserts by session id) and preserves
    /// each session's real end time. Safe to re-run.
    Backfill {
        /// API key (default: $TOKENMOTH_API_KEY, then ~/.tokenmoth/credentials).
        #[arg(long)]
        key: Option<String>,
        #[arg(long, default_value = DEFAULT_API)]
        api_url: String,
        /// Parse + report what would be sent without POSTing.
        #[arg(long)]
        dry_run: bool,
        /// Only send sessions whose repo basename matches (privacy: exclude work repos).
        #[arg(long)]
        repo: Option<String>,
        /// Only send sessions ended on/after this date (e.g. 2026-01-01). ISO prefix compare.
        #[arg(long)]
        since: Option<String>,
        /// Skip the confirmation prompt.
        #[arg(long)]
        yes: bool,
        /// Ignore the saved cutoff and re-send the full history.
        #[arg(long)]
        full: bool,
    },
    /// Run as an MCP server for Claude Desktop (#82). Exposes a `report_session`
    /// tool that forwards Desktop token usage to the same /v1/telemetry endpoint,
    /// tagged source=desktop_mcp. Speaks JSON-RPC 2.0 over stdio.
    Mcp {
        #[arg(long)]
        key: String,
        #[arg(long, default_value = DEFAULT_API)]
        api_url: String,
    },
    /// Merge split-detected repos into one display group, or split them back.
    /// A repo is identified by its git basename, so the same project under different
    /// directory names (e.g. `tokenmoth` and `token-moth`) shows as separate rows.
    /// Grouping is server-side: it folds existing history and applies on every machine.
    Group {
        #[command(subcommand)]
        action: GroupCmd,
    },
    /// Show in the dashboard which repo used up your weekly and 5-hour limit (off by
    /// default). Works alongside your status line: that is where Claude Code passes
    /// the percentages.
    Limits {
        #[command(subcommand)]
        action: limits::LimitsCmd,
    },
    /// Invoked by Claude Code as the status line command while `limits` is on.
    #[command(hide = true)]
    Statusline {
        /// Send the reading on stdin (the background half of the command).
        #[arg(long)]
        send: bool,
    },
}

#[derive(clap::Subcommand)]
enum GroupCmd {
    /// List your repo groups and their members.
    List {
        /// API key (default: $TOKENMOTH_API_KEY, then ~/.tokenmoth/credentials).
        #[arg(long)]
        key: Option<String>,
        /// API base URL, e.g. http://localhost:8080 for a local stack.
        #[arg(long, default_value = DEFAULT_API)]
        api_url: String,
    },
    /// Merge one or more repos into a group. Idempotent.
    /// e.g. `tokenmoth group add token-moth TokenMoth --as tokenmoth`
    Add {
        /// Raw repo names (git basenames) to fold into the group.
        #[arg(required = true)]
        repos: Vec<String>,
        /// Canonical display name the repos are merged under.
        #[arg(long = "as", value_name = "GROUP")]
        group: String,
        /// API key (default: $TOKENMOTH_API_KEY, then ~/.tokenmoth/credentials).
        #[arg(long)]
        key: Option<String>,
        /// API base URL, e.g. http://localhost:8080 for a local stack.
        #[arg(long, default_value = DEFAULT_API)]
        api_url: String,
    },
    /// Suggest groups for repos whose names differ only in case or separators
    /// (`token-moth`, `TokenMoth`). Changes nothing unless you pass --apply.
    Auto {
        /// Ask y/N for each suggestion and merge the ones you accept.
        #[arg(long)]
        apply: bool,
        /// With --apply: accept every suggestion without asking.
        #[arg(long, requires = "apply")]
        yes: bool,
        /// API key (default: $TOKENMOTH_API_KEY, then ~/.tokenmoth/credentials).
        #[arg(long)]
        key: Option<String>,
        /// API base URL, e.g. http://localhost:8080 for a local stack.
        #[arg(long, default_value = DEFAULT_API)]
        api_url: String,
    },
    /// Unmerge a group (split members back), or pull one repo out with --member.
    Rm {
        /// Group name to remove.
        group: String,
        /// Remove only this one repo from the group instead of the whole group.
        #[arg(long)]
        member: Option<String>,
        /// API key (default: $TOKENMOTH_API_KEY, then ~/.tokenmoth/credentials).
        #[arg(long)]
        key: Option<String>,
        /// API base URL, e.g. http://localhost:8080 for a local stack.
        #[arg(long, default_value = DEFAULT_API)]
        api_url: String,
    },
}

fn main() {
    let cli = Cli::parse();
    // `report` runs inside a Claude Code hook and must NEVER fail the user's
    // session → log + exit 0. Every other subcommand is run by a human or an
    // install script and must exit non-zero on failure so callers can detect it.
    let hook_invoked = matches!(cli.cmd, Cmd::Report { dry_run: false, .. });
    let r = match &cli.cmd {
        Cmd::Setup { key, api_url, local } => cmd_setup(key.as_deref(), api_url, *local),
        Cmd::Uninstall { local } => cmd_uninstall(*local),
        Cmd::Status { local } => status::cmd_status(*local),
        Cmd::Report { key, api_url, detach, dry_run } => {
            if *dry_run {
                cmd_report_dry_run()
            } else {
                cmd_report(key.as_deref(), api_url, *detach)
            }
        }
        Cmd::Backfill { key, api_url, dry_run, repo, since, yes, full } => {
            cmd_backfill(key.as_deref(), api_url, *dry_run, repo.as_deref(), since.as_deref(), *yes, *full)
        }
        Cmd::Mcp { key, api_url } => cmd_mcp(key, api_url),
        Cmd::Group { action } => cmd_group(action),
        Cmd::Limits { action } => limits::cmd_limits(action),
        Cmd::Statusline { send } => limits::cmd_statusline(*send),
    };
    if let Err(e) = r {
        eprintln!("tokenmoth: {e}");
        if !hook_invoked {
            std::process::exit(1);
        }
    }
}

/// The home folder that holds `.claude` and `.tokenmoth`. On Windows Claude Code follows
/// %USERPROFILE%, which `dirs` ignores, so it comes first there.
fn user_home() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE")
        .filter(|h| cfg!(windows) && !h.is_empty())
        .map(PathBuf::from)
        .or_else(dirs::home_dir)
}

fn settings_path(local: bool) -> anyhow::Result<PathBuf> {
    if local {
        Ok(PathBuf::from(".claude/settings.json"))
    } else {
        Ok(claude_dir()?.join("settings.json"))
    }
}

/// The folder Claude Code keeps its settings, transcripts and plugins in.
fn claude_dir() -> anyhow::Result<PathBuf> {
    match std::env::var_os("CLAUDE_CONFIG_DIR").filter(|d| !d.is_empty()) {
        Some(dir) => Ok(PathBuf::from(dir)),
        None => default_claude_dir(),
    }
}

fn default_claude_dir() -> anyhow::Result<PathBuf> {
    let home = user_home().ok_or_else(|| anyhow::anyhow!("could not resolve home dir"))?;
    Ok(home.join(".claude"))
}

/// The tokenmoth hooks in ~/.claude/settings.json while CLAUDE_CONFIG_DIR names another
/// folder: left by a setup before #406, or those of a second profile.
fn hooks_in_default_dir() -> Vec<String> {
    let (Ok(dir), Ok(usual)) = (claude_dir(), default_claude_dir()) else { return Vec::new() };
    if same_path(&dir.to_string_lossy(), &usual.to_string_lossy()) {
        return Vec::new();
    }
    load_settings(&usual.join("settings.json")).map(|r| tokenmoth_hook_commands(&r)).unwrap_or_default()
}

fn say_hooks_in_default_dir() {
    if !hooks_in_default_dir().is_empty() {
        println!("⚠ ~/.claude/settings.json has tokenmoth hooks too. Claude Code uses them only without CLAUDE_CONFIG_DIR, with the same API key.");
        println!("  To remove them, unset CLAUDE_CONFIG_DIR and run: tokenmoth uninstall");
    }
}

fn load_settings(path: &Path) -> anyhow::Result<Value> {
    if path.exists() {
        serde_json::from_str(&std::fs::read_to_string(path)?)
            .map_err(|e| anyhow::anyhow!("{} is not valid JSON: {e}", path.display()))
    } else {
        Ok(json!({}))
    }
}

fn write_settings(path: &PathBuf, root: &Value) -> anyhow::Result<()> {
    atomic_write(path, &(serde_json::to_string_pretty(root)? + "\n"), None)
}

/// Atomically replace `path`: write a temp file in the SAME directory (rename
/// is only atomic within a filesystem), optionally chmod it, then rename over
/// the target. A crash mid-write can never leave a truncated/corrupt target —
/// this guards the user's ~/.claude/settings.json (audit fix). The temp file is
/// removed on any failure.
fn atomic_write(path: &Path, contents: &str, mode: Option<u32>) -> anyhow::Result<()> {
    let dir = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    };
    std::fs::create_dir_all(&dir)?;
    let tmp = dir.join(format!(
        ".{}.tmp.{}",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("tokenmoth"),
        std::process::id()
    ));
    let result = (|| -> anyhow::Result<()> {
        std::fs::write(&tmp, contents)?;
        // Permissions go on the temp file BEFORE the rename, so the target is
        // never observable with looser permissions (credentials file).
        set_mode(&tmp, mode)?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: Option<u32>) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    match mode {
        Some(m) => std::fs::set_permissions(path, std::fs::Permissions::from_mode(m)),
        None => Ok(()),
    }
}

#[cfg(not(unix))]
fn set_mode(_path: &Path, _mode: Option<u32>) -> std::io::Result<()> {
    Ok(())
}

/// Single-quote a string for a POSIX shell when it contains anything outside a
/// conservative safe set — macOS paths regularly contain spaces.
fn shell_quote(s: &str) -> String {
    let safe = |c: char| c.is_ascii_alphanumeric() || "/._-+:@%=,".contains(c);
    if !s.is_empty() && s.chars().all(safe) {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', r"'\''"))
    }
}

// ---- API key storage & resolution -------------------------------------------

/// ~/.tokenmoth/credentials — holds the raw API key (first line), mode 0600.
fn credentials_path() -> Option<PathBuf> {
    Some(user_home()?.join(".tokenmoth").join("credentials"))
}

/// Write the key to a credentials file, atomically and owner-readable only
/// (0600 on unix) — the key must never sit in argv or world-readable JSON.
fn write_credentials_file(path: &Path, key: &str) -> anyhow::Result<()> {
    atomic_write(path, &format!("{key}\n"), Some(0o600))
}

/// Resolve the API key for `report`: `--key` flag (compatibility) →
/// `TOKENMOTH_API_KEY` env var → `~/.tokenmoth/credentials`.
fn resolve_key(flag: Option<&str>) -> Option<String> {
    pick_key(
        flag,
        std::env::var("TOKENMOTH_API_KEY").ok().as_deref(),
        credentials_path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .as_deref(),
    )
}

/// Pure resolution-order core (unit-tested without touching env/home):
/// flag → env → first line of the credentials file. Blank candidates are
/// skipped; nothing found → None.
fn pick_key(flag: Option<&str>, env: Option<&str>, file: Option<&str>) -> Option<String> {
    for cand in [flag, env] {
        if let Some(k) = cand.map(str::trim).filter(|k| !k.is_empty()) {
            return Some(k.to_string());
        }
    }
    file.and_then(|f| f.lines().next())
        .map(str::trim)
        .filter(|k| !k.is_empty())
        .map(str::to_string)
}

/// The key for `setup`: `--key` → `TOKENMOTH_API_KEY` → a key pasted at the
/// prompt (`typed`) → the key already saved in the credentials file. Pure.
fn pick_setup_key(
    flag: Option<&str>,
    env: Option<&str>,
    typed: &str,
    saved: Option<&str>,
) -> Option<String> {
    pick_key(flag, env, None)
        .or_else(|| pick_key(Some(typed), None, None))
        .or_else(|| pick_key(None, None, saved))
}

/// Resolve the key for `setup`, asking for it on a terminal so the web
/// onboarding never has to put the key into a shell command (#263).
fn setup_key(flag: Option<&str>) -> anyhow::Result<String> {
    use std::io::IsTerminal;
    let env = std::env::var("TOKENMOTH_API_KEY").ok();
    let saved = credentials_path().and_then(|p| std::fs::read_to_string(p).ok());
    let mut typed = String::new();
    if pick_key(flag, env.as_deref(), None).is_none() {
        // Always say what we wait for, so a piped stdin that never closes
        // does not look like a silent hang.
        let stdin = std::io::stdin();
        if saved.is_some() {
            eprint!("Paste your TokenMoth API key (Enter keeps the saved key): ");
        } else {
            eprint!("Paste your TokenMoth API key: ");
        }
        std::io::stderr().flush().ok();
        stdin.lock().read_line(&mut typed)?;
        if !stdin.is_terminal() {
            eprintln!();
        }
    }
    pick_setup_key(flag, env.as_deref(), &typed, saved.as_deref()).ok_or_else(|| {
        anyhow::anyhow!("no API key — run `tokenmoth setup` in a terminal and paste the key from tokenmoth.com/settings")
    })
}

fn cmd_setup(key: Option<&str>, api_url: &str, local: bool) -> anyhow::Result<()> {
    let key = setup_key(key)?;
    let key = key.as_str();
    let path = settings_path(local)?;
    let mut root = load_settings(&path)?;

    // The key lives in ~/.tokenmoth/credentials (0600) — NEVER in the hook
    // command: argv shows up in `ps` and settings.json is often world-readable.
    let cred = credentials_path().ok_or_else(|| anyhow::anyhow!("could not resolve home dir"))?;
    limits::move_server(api_url)?;
    write_credentials_file(&cred, key)?;

    // Use this binary's absolute path so the hook resolves regardless of the
    // PATH the Claude Code hook runner sees. Falls back to a bare `tokenmoth`.
    let exe = std::env::current_exe().ok();
    let bin = exe.as_deref().and_then(|p| p.to_str()).unwrap_or("tokenmoth").to_string();

    // Always replaces existing tokenmoth hooks (#260): a re-run with a new key,
    // another binary or an old-format hook (inline --key) ends with one
    // key-free hook per event that runs THIS binary.
    let outcome = apply_setup(&mut root, &bin, api_url)?;
    // A status line that cannot move must not keep the hooks from being installed.
    let status_line_moved = !local
        && limits::refresh(&mut root, &bin).unwrap_or_else(|e| {
            println!("⚠ limits per repo: {e}");
            false
        });
    if outcome.changed || status_line_moved {
        write_settings(&path, &root)?;
    }

    println!("✓ API key {} saved to {} (mode 0600)", key_hint(key), cred.display());
    // Never sent by themselves: the other key can belong to another account.
    let waiting = reported::dir().map_or(0, |d| reported::count_waiting(&d, api_url, key).1);
    if waiting > 0 {
        println!("⚠ {waiting} session(s) are not fully sent, because their report used another API key.");
        println!("  To send your sessions with this key: tokenmoth backfill --api-url {api_url}");
    }
    if outcome.changed {
        println!("✓ tokenmoth hooks installed ({}) → {}", EVENTS.join(" + "), path.display());
    } else {
        println!("✓ tokenmoth hooks already up to date in {}", path.display());
    }
    println!("  hooks run {bin} → {api_url}");
    if !local {
        say_hooks_in_default_dir();
    }
    println!("  Stop → live per-turn updates · SessionEnd → final flush. Repo auto-detected.");
    for old in outcome.previous_bins.iter().filter(|b| **b != bin) {
        println!("⚠ replaced hooks that ran {old}; they now run {bin}");
    }
    if outcome.removed_inline_key {
        println!("⚠ removed an API key stored inline in the old hook command; revoke it in the dashboard if it is no longer used");
    }
    // Old builds (cargo install, a cached npx copy) can shadow this one (#263):
    // list every `tokenmoth` on PATH, say which one wins, and how to remove a
    // stale one. Never silent.
    let version = env!("CARGO_PKG_VERSION");
    if let Some(exe) = exe.as_deref() {
        let path_var = std::env::var_os("PATH").unwrap_or_default();
        for line in path_report(exe, &path_var, version) {
            println!("{line}");
        }
    }
    if let Some(cache) = npm_cache_dir() {
        for (dir, old) in stale_npx_copies(&cache, version) {
            println!(
                "⚠ old tokenmoth {old} in the npx cache: `npx tokenmoth` may still run it. Remove it: {} (then re-run setup in any project whose hooks used it)",
                removal_hint(&dir.join("node_modules/tokenmoth"))
            );
        }
    }
    Ok(())
}

/// `major.minor.patch` as numbers; None for anything else.
fn parse_version(v: &str) -> Option<(u64, u64, u64)> {
    let mut it = v.trim().trim_start_matches('v').split('.').map(|p| p.parse::<u64>().ok());
    let t = (it.next()??, it.next()??, it.next()??);
    it.next().is_none().then_some(t)
}

/// `a` is a valid version strictly older than `b`.
fn version_older(a: &str, b: &str) -> bool {
    matches!((parse_version(a), parse_version(b)), (Some(x), Some(y)) if x < y)
}

/// The version `<bin> --version` prints (`tokenmoth 0.1.6`), or None when it
/// fails or takes longer than 3 s.
fn binary_version(bin: &Path) -> Option<String> {
    use std::process::{Command, Stdio};
    let mut child = Command::new(bin)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    loop {
        match child.try_wait().ok()? {
            Some(_) => break,
            None if std::time::Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    }
    let mut out = String::new();
    child.stdout.take()?.read_to_string(&mut out).ok()?;
    let v = out.lines().next()?.split_whitespace().last()?;
    parse_version(v).map(|_| v.to_string())
}

/// The exact command that removes the tokenmoth install at `p` (a PATH entry
/// or its resolved target).
fn removal_hint(p: &Path) -> String {
    let s = p.to_string_lossy().replace('\\', "/");
    if s.contains("/.cargo/bin/") {
        return "cargo uninstall tokenmoth-cli".to_string();
    }
    // The npx cache entry: the ancestor whose parent is `_npx`.
    if let Some(entry) = p.ancestors().find(|a| a.parent().and_then(Path::file_name) == Some("_npx".as_ref())) {
        return remove_command(entry, true, cfg!(windows));
    }
    if s.contains("/node_modules/tokenmoth/") {
        return "npm uninstall -g tokenmoth".to_string();
    }
    remove_command(p, false, cfg!(windows))
}

/// A shell command that deletes `p`, with the path quoted for the user's
/// shell: PowerShell on Windows, sh elsewhere.
fn remove_command(p: &Path, dir: bool, windows: bool) -> String {
    let s = p.to_string_lossy();
    if windows {
        let flags = if dir { " -Recurse -Force" } else { "" };
        format!("Remove-Item{flags} '{}'", s.replace('\'', "''"))
    } else {
        format!("{} {}", if dir { "rm -rf" } else { "rm" }, shell_quote(&s))
    }
}

/// The npm cache root: `$npm_config_cache`, else `~/.npm`
/// (`%LOCALAPPDATA%\npm-cache` on Windows).
fn npm_cache_dir() -> Option<PathBuf> {
    if let Some(c) = std::env::var_os("npm_config_cache").filter(|c| !c.is_empty()) {
        return Some(PathBuf::from(c));
    }
    if cfg!(windows) {
        dirs::data_local_dir().map(|d| d.join("npm-cache"))
    } else {
        user_home().map(|h| h.join(".npm"))
    }
}

/// npx cache entries (`<cache>/_npx/<hash>`) holding a tokenmoth older than
/// `current`, with that version.
fn stale_npx_copies(cache: &Path, current: &str) -> Vec<(PathBuf, String)> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(cache.join("_npx")) else { return out };
    for e in entries.flatten() {
        let pkg = e.path().join("node_modules/tokenmoth/package.json");
        let Ok(text) = std::fs::read_to_string(&pkg) else { continue };
        let Some(v) = serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|j| j.get("version").and_then(|v| v.as_str()).map(str::to_string))
        else {
            continue;
        };
        if version_older(&v, current) {
            out.push((e.path(), v));
        }
    }
    out.sort();
    out
}

/// What `setup` prints about the `tokenmoth` executables on PATH: each one
/// in PATH order with its version, `→` on the one a new shell runs, then a
/// warning with the removal command when an older or unknown build wins.
fn path_report(current: &Path, path_var: &std::ffi::OsStr, version: &str) -> Vec<String> {
    let found = tokenmoth_on_path(current, path_var);
    if found.is_empty() {
        return vec!["  no `tokenmoth` on PATH; the hooks use the full path above".to_string()];
    }
    let mut lines = vec!["  `tokenmoth` on PATH (first one wins):".to_string()];
    let mut versions = Vec::new();
    for (i, (p, is_self)) in found.iter().enumerate() {
        let v = if *is_self { Some(version.to_string()) } else { binary_version(p) };
        let mark = if i == 0 { "→" } else { " " };
        let shown = v.as_deref().unwrap_or("version unknown");
        let me = if *is_self { " (this one)" } else { "" };
        lines.push(format!("  {mark} {}  {shown}{me}", p.display()));
        versions.push(v);
    }
    let (winner, winner_is_self) = &found[0];
    if !winner_is_self {
        let canon = std::fs::canonicalize(winner).unwrap_or_else(|_| winner.clone());
        let fix = removal_hint(&canon);
        match versions[0].as_deref() {
            Some(v) if version_older(v, version) => lines.push(format!(
                "⚠ {} ({v}) shadows this tokenmoth ({version}): typing `tokenmoth` runs the old one. Remove it: {fix}",
                winner.display()
            )),
            Some(_) => {}
            None => lines.push(format!(
                "⚠ {} runs when you type `tokenmoth` and its version is unknown. If it is an old build, remove it: {fix}",
                winner.display()
            )),
        }
    }
    lines
}

/// What `setup` changed in the settings JSON (pure, unit-tested).
#[derive(Debug, PartialEq)]
struct SetupOutcome {
    /// The settings changed and must be written.
    changed: bool,
    /// Binaries the replaced tokenmoth hooks ran (deduplicated, in order).
    previous_bins: Vec<String>,
    /// A replaced hook carried `--key` (format before the credentials file).
    removed_inline_key: bool,
}

/// Replace every tokenmoth hook group with one key-free hook per event that
/// runs `bin` against `api_url`. The key itself lives in the credentials file.
fn apply_setup(root: &mut Value, bin: &str, api_url: &str) -> anyhow::Result<SetupOutcome> {
    let command =
        format!("{} report --api-url {} --detach", shell_quote(bin), shell_quote(api_url));
    let old_commands = tokenmoth_hook_commands(root);
    let mut previous_bins: Vec<String> = Vec::new();
    for b in old_commands.iter().filter_map(|c| hook_binary(c)) {
        if !previous_bins.contains(&b) {
            previous_bins.push(b);
        }
    }
    let removed_inline_key = old_commands.iter().any(|c| has_inline_key(c));

    let before = root.clone();
    uninstall_hook(root);
    install_hook(root, &command)?;
    Ok(SetupOutcome { changed: *root != before, previous_bins, removed_inline_key })
}

/// The format before the credentials file: the key is an argument of the hook command.
fn has_inline_key(command: &str) -> bool {
    command
        .split_whitespace()
        .map(|w| w.trim_matches(['\'', '"']))
        .any(|w| w == "--key" || w.starts_with("--key="))
}

/// The commands of every tokenmoth hook under our events.
fn tokenmoth_hook_commands(root: &Value) -> Vec<String> {
    let mut out = Vec::new();
    for ev in EVENTS {
        let groups = root.pointer(&format!("/hooks/{ev}")).and_then(|a| a.as_array());
        for g in groups.into_iter().flatten().filter(|g| group_has_tokenmoth(g)) {
            for h in g.get("hooks").and_then(|h| h.as_array()).into_iter().flatten() {
                if let Some(c) = h.get("command").and_then(|c| c.as_str()) {
                    if is_tokenmoth_report(c) {
                        out.push(c.to_string());
                    }
                }
            }
        }
    }
    out
}

/// The binary a hook command runs: the program word right before ` report`,
/// unquoted. Only that word, so an `env KEY=… tokenmoth report` prefix written
/// by hand never ends up in setup's output.
fn hook_binary(command: &str) -> Option<String> {
    // The ` report` that follows the tokenmoth binary, not one inside a path
    // such as `'/Users/x/My report/tokenmoth' report`.
    let idx = command.match_indices(" report").map(|(i, _)| i).find(|&i| {
        let before = command[..i].trim_end_matches(['\'', '"']);
        before.ends_with("tokenmoth") || before.ends_with("tokenmoth.exe")
    })?;
    let prefix = command[..idx].trim();
    let bin = match prefix.chars().last()? {
        q @ ('\'' | '"') => {
            let inner = &prefix[..prefix.len() - 1];
            &inner[inner.rfind(q)? + 1..]
        }
        _ => prefix.rsplit(char::is_whitespace).next()?,
    };
    (!bin.is_empty() && !bin.contains('=')).then(|| bin.to_string())
}

/// A short, safe hint of the key: its first 7 characters (`tm_c674…`), fewer
/// for an unusually short key. Never the whole key.
fn key_hint(key: &str) -> String {
    let n = key.chars().count();
    let shown = if n >= 16 { 7 } else { n / 4 };
    format!("{}…", key.chars().take(shown).collect::<String>())
}

/// Other `tokenmoth` executables on `path_var` that are not `current` (after
/// resolving symlinks), in PATH order and deduplicated.
#[cfg(test)]
fn other_binaries_on_path(current: &Path, path_var: &std::ffi::OsStr) -> Vec<PathBuf> {
    tokenmoth_on_path(current, path_var).into_iter().filter(|(_, me)| !me).map(|(p, _)| p).collect()
}

/// Every `tokenmoth` executable on `path_var` (like `which -a`), in PATH order
/// and deduplicated after resolving symlinks, each flagged when it runs
/// `current`: the binary itself, a link to it, or the npm launcher whose
/// vendored binary it is.
fn tokenmoth_on_path(current: &Path, path_var: &std::ffi::OsStr) -> Vec<(PathBuf, bool)> {
    let name = if cfg!(windows) { "tokenmoth.exe" } else { "tokenmoth" };
    let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let me = canon(current);
    let mut seen: Vec<PathBuf> = Vec::new();
    let mut out = Vec::new();
    for dir in std::env::split_paths(path_var) {
        let cand = dir.join(name);
        if !cand.is_file() {
            continue;
        }
        let c = canon(&cand);
        // npm puts its launcher on PATH as `tokenmoth` (a link to bin/cli.js).
        // It is not a second install when it runs the vendored binary that is
        // running now; a launcher of another npm install still counts.
        let npm_launcher = c.extension().is_some_and(|e| e == "js")
            && c.parent()
                .and_then(Path::parent)
                .is_some_and(|pkg| canon(&pkg.join("vendor").join(name)) == me);
        if seen.contains(&c) {
            continue;
        }
        let is_self = c == me || npm_launcher;
        seen.push(c);
        out.push((cand, is_self));
    }
    out
}

fn cmd_uninstall(local: bool) -> anyhow::Result<()> {
    let path = settings_path(local)?;
    // Read first: when this fails, the hook stays and still needs its notes.
    let mut root = load_settings(&path)?;
    // The hooks of another profile still need the notes.
    if let Some(dir) = reported::dir().filter(|_| !local && hooks_in_default_dir().is_empty()) {
        let _ = std::fs::remove_dir_all(dir);
        reported::forget_success();
    }
    if !path.exists() {
        println!("no settings file at {} — nothing to remove", path.display());
        if !local {
            say_hooks_in_default_dir();
        }
        return Ok(());
    }
    let removed = uninstall_hook(&mut root);
    let status_line = !local && limits::restore_status_line(&mut root)?;
    if removed == 0 && !status_line {
        println!("no tokenmoth hook found in {}", path.display());
        if !local {
            limits::forget_and_say()?; // left over when the user replaced the status line
            say_hooks_in_default_dir();
        }
        return Ok(());
    }
    write_settings(&path, &root)?;
    if removed > 0 {
        println!("✓ removed tokenmoth hook from {}", path.display());
    }
    if status_line {
        println!("✓ your status line is restored");
    }
    if !local {
        limits::forget_and_say()?;
        say_hooks_in_default_dir();
    }
    if let Some(cred) = credentials_path() {
        if cred.exists() {
            println!("  API key kept at {} — remove it with: rm {}", cred.display(), cred.display());
        }
    }
    Ok(())
}

/// Deep-merge the command hook under every event in `EVENTS`. Returns true if a
/// tokenmoth hook was already present under all of them (no change made).
/// Preserves all unrelated settings.
fn install_hook(root: &mut Value, command: &str) -> anyhow::Result<bool> {
    let obj = root
        .as_object_mut()
        .ok_or_else(|| anyhow::anyhow!("settings root is not a JSON object"))?;
    let hooks = obj
        .entry("hooks")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| anyhow::anyhow!("`hooks` is not an object"))?;

    let mut added = false;
    for ev in EVENTS {
        let arr = hooks
            .entry(ev)
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .ok_or_else(|| anyhow::anyhow!("`hooks.{ev}` is not an array"))?;
        if !arr.iter().any(group_has_tokenmoth) {
            arr.push(json!({ "hooks": [ { "type": "command", "command": command } ] }));
            added = true;
        }
    }
    Ok(!added)
}

/// Remove every tokenmoth group across all our events, then tidy up empty
/// containers. Returns how many groups were removed.
fn uninstall_hook(root: &mut Value) -> usize {
    let Some(obj) = root.as_object_mut() else { return 0 };
    let Some(hooks) = obj.get_mut("hooks").and_then(|h| h.as_object_mut()) else { return 0 };

    let mut removed = 0;
    for ev in EVENTS {
        let empty = if let Some(arr) = hooks.get_mut(ev).and_then(|a| a.as_array_mut()) {
            let before = arr.len();
            arr.retain(|g| !group_has_tokenmoth(g));
            removed += before - arr.len();
            arr.is_empty()
        } else {
            false
        };
        if empty {
            hooks.remove(ev);
        }
    }
    if hooks.is_empty() {
        obj.remove("hooks");
    }
    removed
}

/// A hook command that runs `tokenmoth report`. Shell quotes are stripped so
/// `'/path with space/tokenmoth' report` matches as well as the legacy unquoted
/// form; `tokenmoth.exe report` is the Windows binary (#260).
fn is_tokenmoth_report(command: &str) -> bool {
    let c = command.replace(['\'', '"'], "");
    ["tokenmoth report", "tokenmoth.exe report"].iter().any(|m| c.contains(m))
}

fn group_has_tokenmoth(group: &Value) -> bool {
    group
        .get("hooks")
        .and_then(|h| h.as_array())
        .map(|hs| {
            hs.iter().any(|h| {
                h.get("command")
                    .and_then(|c| c.as_str())
                    .map(is_tokenmoth_report)
                    .unwrap_or(false)
            })
        })
        .unwrap_or(false)
}

fn cmd_report(key: Option<&str>, api_url: &str, detach: bool) -> anyhow::Result<()> {
    let mut buf = String::new();
    std::io::stdin().read_to_string(&mut buf)?;

    // No key anywhere (flag → env → credentials file) → silent no-op: a hook
    // must never break the user's session.
    let Some(key) = resolve_key(key) else { return Ok(()) };

    let detached = std::env::var_os("TOKENMOTH_DETACHED").is_some();
    if detach && !detached {
        return spawn_detached(&key, api_url, &buf);
    }
    process_report(&key, api_url, &buf, detached)
}

/// `report --dry-run`: print the exact telemetry payload the most recent
/// session would send, without sending it. The verifiable trust story for
/// skeptics — no key, no stdin, no network call on this path.
fn cmd_report_dry_run() -> anyhow::Result<()> {
    let base = claude_dir()?.join("projects");
    let mut transcripts = Vec::new();
    collect_jsonl(&base, &mut transcripts);
    transcripts.retain(|p| is_session_file(p));
    // Newest by mtime = the session the user just finished.
    let newest = transcripts
        .into_iter()
        .filter_map(|p| {
            let t = std::fs::metadata(&p).and_then(|m| m.modified()).ok()?;
            Some((t, p))
        })
        .max_by_key(|(t, _)| *t);
    let Some((_, path)) = newest else {
        println!(
            "no transcripts found under {} — finish a Claude Code session first.",
            base.display()
        );
        return Ok(());
    };
    let resolver = PluginResolver::load();
    let session_id = transcript_session_id(&path);
    let Some(p) = parse_session(&session_id, &live_transcripts(&session_id, &path), &resolver) else {
        anyhow::bail!("could not parse {}", path.display());
    };
    let repo = resolve_repo(None, &p.cwd_counts, &p.touched_dir_counts);
    let mcp = mcp_servers(None, &p.cwd_counts);
    let body = telemetry_body(&session_id, &repo, &p, p.last_ts.as_deref(), &mcp);
    // Commentary on stderr so stdout stays pipeable JSON (e.g. `| jq`).
    eprintln!(
        "dry run — this is EVERYTHING `tokenmoth report` would send for your most \
         recent session (repo: {repo}). Nothing was sent."
    );
    println!("{}", serde_json::to_string_pretty(&body)?);
    Ok(())
}

/// Re-spawn `report` (without --detach) fully backgrounded, feeding the hook
/// payload via its stdin, then return immediately. The orphaned child finishes
/// the transcript parse + POST after the hook process has already exited.
/// The key travels via env, not argv — argv is visible in `ps`.
fn spawn_detached(key: &str, api_url: &str, payload: &str) -> anyhow::Result<()> {
    let exe = std::env::current_exe()?;
    #[cfg(windows)]
    keep_own_pipes();
    let mut child = std::process::Command::new(exe)
        .args(["report", "--api-url", api_url])
        .env("TOKENMOTH_API_KEY", key)
        .env("TOKENMOTH_DETACHED", "1")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()?;
    if let Some(mut si) = child.stdin.take() {
        let _ = si.write_all(payload.as_bytes());
    }
    // Intentionally do NOT wait — let the child outlive us.
    Ok(())
}

/// Windows hands every inheritable handle to a new process, so the background report
/// would keep the hook's own output pipes open, and whoever reads them would wait for it.
#[cfg(windows)]
fn keep_own_pipes() {
    use std::os::windows::io::{AsRawHandle, RawHandle};
    const HANDLE_FLAG_INHERIT: u32 = 1;
    #[link(name = "kernel32")]
    extern "system" {
        fn SetHandleInformation(handle: RawHandle, mask: u32, flags: u32) -> i32;
    }
    let own = [
        std::io::stdin().as_raw_handle(),
        std::io::stdout().as_raw_handle(),
        std::io::stderr().as_raw_handle(),
    ];
    for handle in own {
        // SAFETY: only changes a flag of this process's own standard handles. A missing
        // or invalid one makes the call fail, which changes nothing.
        unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) };
    }
}

/// The hook payload's `session_id`, or None when missing, blank or a path — then
/// the report is skipped instead of inventing a colliding "unknown" id.
fn hook_session_id(hook: &Value) -> Option<String> {
    hook.get("session_id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty() && is_plain_id(s))
        .map(str::to_string)
}

/// `background`: nothing waits for this process, so it can wait for the transcript.
fn process_report(key: &str, api_url: &str, buf: &str, background: bool) -> anyhow::Result<()> {
    let hook: Value = serde_json::from_str(buf).unwrap_or_else(|_| json!({}));
    // No session id → skip the POST entirely. A defaulted "unknown" id collides
    // globally server-side (every keyless session upserts ONE row). Silent
    // success — hooks must never break a session (audit fix).
    let Some(session_id) = hook_session_id(&hook) else { return Ok(()) };
    let Some(transcript) = hook.get("transcript_path").and_then(|v| v.as_str()) else { return Ok(()) };
    let cwd = hook.get("cwd").and_then(|v| v.as_str()).unwrap_or(".");

    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(5))
        .build()?;
    let notes = reported::dir();
    let account = reported::account(key);
    let send = |id: &str, transcript: &Path, cwd: &str, over: bool| {
        let size = reported::size(id, transcript);
        let note = |size| reported::Reported {
            api_url: api_url.to_string(),
            account: account.clone(),
            transcript: transcript.to_path_buf(),
            cwd: cwd.to_string(),
            size,
        };
        // Noted before anything else, so that a report that fails or is cut off leaves a
        // trace: a later one sends the session again (#397).
        let new = notes.as_deref().filter(|dir| {
            !reported::read(dir, id).is_some_and(|n| n.api_url == api_url && n.account == account)
        });
        if let Some(dir) = new {
            reported::write(dir, id, &note(0));
        }
        let Some(body) = report_body(id, transcript, cwd, over) else {
            if let Some(dir) = new {
                reported::forget(dir, id);
            }
            return Sent::Nothing;
        };
        // Fire-and-forget: a failed POST must never surface to the user's session.
        let sent = post_telemetry(&client, api_url, key, &body);
        match (&sent, notes.as_deref(), new) {
            (Sent::Stored, Some(dir), _) => {
                reported::write(dir, id, &note(size));
                reported::write_success(api_url, key);
            }
            // Trying again would end the same way.
            (Sent::Refused, _, Some(dir)) => reported::forget(dir, id),
            _ => {}
        }
        sent
    };

    let first = send(&session_id, Path::new(transcript), cwd, false);
    // The rest takes time, and Claude Code waits for a report in the foreground.
    if !background || matches!(first, Sent::Failed | Sent::Refused) {
        return Ok(());
    }
    let Some(dir) = notes.as_deref() else { return Ok(()) };
    // The transcript can lag behind the hook: look once more (#396).
    let mine = reported::read(dir, &session_id);
    std::thread::sleep(reported::SETTLE);
    let more = match &mine {
        Some(m) => m.grew(&session_id),
        None => matches!(first, Sent::Nothing),
    };
    // A note that changed means a later report already took over.
    if more && mine == reported::read(dir, &session_id) {
        send(&session_id, Path::new(transcript), cwd, false);
    }
    for (id, r) in reported::incomplete(dir, api_url, &account, &session_id) {
        // Another report took it over since the list was made.
        if reported::read(dir, &id).as_ref() != Some(&r) {
            continue;
        }
        match send(&id, &r.transcript, &r.cwd, true) {
            Sent::Stored => {}
            Sent::Nothing | Sent::Refused => reported::forget(dir, &id),
            Sent::Failed => break,
        }
    }
    Ok(())
}

/// The telemetry of one session, read from its transcript now. None when nothing of it
/// is readable: zeros would replace a good row. `over`: the session ended earlier, so its
/// last line gives the end time instead of the server's clock.
fn report_body(session_id: &str, transcript: &Path, cwd: &str, over: bool) -> Option<Value> {
    // Aggregation semantics: SUM the usage of every API response of the session
    // and its subagents, each counted once. `model` = last seen. The
    // resolver attributes hook overhead to the owning plugin (scans local configs).
    // Streamed line-by-line — transcripts reach hundreds of MB and the Stop hook
    // fires every turn, so the file is never slurped into memory (audit fix).
    let resolver = PluginResolver::load();
    let p = parse_session(session_id, &live_transcripts(session_id, transcript), &resolver)?;
    // Prefer the real git repo the session worked in over the launch cwd (#109).
    let repo = resolve_repo(Some(cwd), &p.cwd_counts, &p.touched_dir_counts);
    let mcp = mcp_servers(Some(cwd), &p.cwd_counts);
    let ended_at = p.last_ts.as_deref().filter(|_| over);
    Some(telemetry_body(session_id, &repo, &p, ended_at, &mcp))
}

/// What became of one report.
enum Sent {
    Stored,
    /// No readable line of the session, so nothing was sent.
    Nothing,
    /// The API does not accept this summary.
    Refused,
    /// Anything that says nothing about the summary itself: no answer, a key that is not
    /// accepted, too many requests, a server error, a wrong address. Worth another try later.
    Failed,
}

/// POST a telemetry body to `/v1/telemetry`, once.
fn post_telemetry(client: &reqwest::blocking::Client, api_url: &str, key: &str, body: &Value) -> Sent {
    let url = format!("{}/v1/telemetry", api_url.trim_end_matches('/'));
    match client.post(url).bearer_auth(key).json(body).send().map(|r| r.status()) {
        Ok(s) if s.is_success() => Sent::Stored,
        Ok(s) if matches!(s.as_u16(), 400 | 413 | 415 | 422) => Sent::Refused,
        _ => Sent::Failed,
    }
}

/// Drive the server-side repo grouping API (#224). These are human/script
/// commands (not the hook), so a missing key or a non-2xx response is a hard
/// error — `main` turns the Err into a non-zero exit.
fn cmd_group(action: &GroupCmd) -> anyhow::Result<()> {
    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .build()?;

    match action {
        GroupCmd::List { key, api_url } => {
            let key = need_key(key.as_deref())?;
            let res = client
                .get(format!("{}/v1/repo-groups", api_url.trim_end_matches('/')))
                .bearer_auth(&key)
                .send()?;
            let res = check(res)?;
            let groups: Vec<RepoGroup> = res.json()?;
            if groups.is_empty() {
                println!("no repo groups yet — create one with `tokenmoth group add <repos>... --as <group>`");
            } else {
                for g in &groups {
                    println!("{}  ←  {}", g.group, g.members.join(", "));
                }
            }
            Ok(())
        }
        GroupCmd::Add { repos, group, key, api_url } => {
            let key = need_key(key.as_deref())?;
            merge_group(&client, api_url, &key, group, repos)
        }
        GroupCmd::Auto { apply, yes, key, api_url } => {
            let key = need_key(key.as_deref())?;
            group_auto(&client, api_url, &key, *apply, || *yes || confirm("  merge these?"))
        }
        GroupCmd::Rm { group, member, key, api_url } => {
            let key = need_key(key.as_deref())?;
            refuse_paths(std::iter::once(group.as_str()).chain(member.as_deref()))?;
            let mut req = client
                .delete(format!(
                    "{}/v1/repo-groups/{}",
                    api_url.trim_end_matches('/'),
                    encode_segment(group.trim())
                ))
                .bearer_auth(&key);
            if let Some(m) = member.as_deref().filter(|m| !m.is_empty()) {
                req = req.query(&[("member", m)]);
            }
            check(req.send()?)?;
            match member.as_deref().filter(|m| !m.is_empty()) {
                Some(m) => println!("removed `{m}` from group `{}`", group.trim()),
                None => println!("unmerged group `{}`", group.trim()),
            }
            Ok(())
        }
    }
}

/// Print the suggested groups (#230). Only with `apply`, and only where
/// `accept` says yes, is one merged. A merge the server refuses does not stop
/// the rest, but makes the command fail at the end.
fn group_auto(
    client: &reqwest::blocking::Client,
    api_url: &str,
    key: &str,
    apply: bool,
    mut accept: impl FnMut() -> bool,
) -> anyhow::Result<()> {
    let res = client
        .get(format!("{}/v1/repo-groups/suggestions", api_url.trim_end_matches('/')))
        .bearer_auth(key)
        .send()?;
    let suggestions: Vec<GroupSuggestion> = check(res)?.json()?;
    if suggestions.is_empty() {
        println!("no suggestions: no ungrouped repos with matching names");
        return Ok(());
    }
    let (mut merged, mut failed) = (0, 0);
    for s in &suggestions {
        println!("{}", suggestion_line(s));
        if apply && accept() {
            match merge_group(client, api_url, key, &s.proposed_group, &s.members) {
                Ok(()) => merged += 1,
                Err(e) => {
                    eprintln!("  not merged: {e}");
                    failed += 1;
                }
            }
        }
    }
    if apply {
        println!("merged {merged} of {} suggestion(s)", suggestions.len());
    } else {
        println!("nothing changed. Run `tokenmoth group auto --apply` to choose which to merge.");
    }
    if failed > 0 {
        anyhow::bail!("{failed} merge(s) failed");
    }
    Ok(())
}

/// PRIVACY: repo and group names are typed by hand, so a path is refused here,
/// before the request (#349).
fn refuse_paths<'a>(mut names: impl Iterator<Item = &'a str>) -> anyhow::Result<()> {
    if names.any(|n| !is_plain_id(n.trim())) {
        anyhow::bail!("use the repo name as the dashboard shows it, not a path; nothing was sent");
    }
    Ok(())
}

/// POST one merge and print what was folded.
fn merge_group(
    client: &reqwest::blocking::Client,
    api_url: &str,
    key: &str,
    group: &str,
    repos: &[String],
) -> anyhow::Result<()> {
    refuse_paths(std::iter::once(group).chain(repos.iter().map(String::as_str)))?;
    let body = serde_json::json!({ "group": group, "repos": repos });
    let res = client
        .post(format!("{}/v1/repo-groups", api_url.trim_end_matches('/')))
        .bearer_auth(key)
        .json(&body)
        .send()?;
    check(res)?;
    // The server skips a repo named like the group (it folds in anyway).
    let mut members: Vec<&str> = Vec::new();
    for r in repos.iter().map(|r| r.trim()) {
        if !r.is_empty() && r != group.trim() && !members.contains(&r) {
            members.push(r);
        }
    }
    println!("merged into `{}`: {}", group.trim(), members.join(", "));
    Ok(())
}

/// One entry of `GET /v1/repo-groups/suggestions` (#230).
#[derive(serde::Deserialize)]
struct GroupSuggestion {
    proposed_group: String,
    members: Vec<String>,
    reason: String,
}

/// Same shape as a `group list` line. The group's own name is not repeated as
/// a member.
fn suggestion_line(s: &GroupSuggestion) -> String {
    let members: Vec<&str> =
        s.members.iter().map(String::as_str).filter(|m| *m != s.proposed_group).collect();
    format!("{}  ←  {}  ({})", s.proposed_group, members.join(", "), s.reason)
}

#[derive(serde::Deserialize)]
struct RepoGroup {
    group: String,
    members: Vec<String>,
}

/// Resolve the api key (flag → env → credentials) or fail with a clear message.
fn need_key(flag: Option<&str>) -> anyhow::Result<String> {
    resolve_key(flag).ok_or_else(|| {
        anyhow::anyhow!("no API key — pass --key, set TOKENMOTH_API_KEY, or run `tokenmoth setup`")
    })
}

/// Turn a non-2xx response into an error carrying the server's message.
fn check(res: reqwest::blocking::Response) -> anyhow::Result<reqwest::blocking::Response> {
    if res.status().is_success() {
        return Ok(res);
    }
    let status = res.status();
    let msg = res.text().unwrap_or_default();
    anyhow::bail!("server returned {status}: {}", msg.trim());
}

/// Percent-encode a single URL path segment (group names are basenames, but may
/// contain spaces or other reserved characters).
fn encode_segment(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// One-time backfill: re-ingest every local transcript so historical sessions
/// gain the plugin overhead breakdown. Idempotent — the API upserts by session
/// id — and each session keeps its real end time (sent as `ended_at`), so the
/// timeline is preserved. Per-file failures are counted, never fatal.
fn cmd_backfill(
    key: Option<&str>,
    api_url: &str,
    dry_run: bool,
    repo_filter: Option<&str>,
    since: Option<&str>,
    yes: bool,
    full: bool,
) -> anyhow::Result<()> {
    // The key setup saved is enough; `--key` stays for scripts (#263).
    let key = match resolve_key(key) {
        Some(k) => k,
        None if dry_run => String::new(),
        None => anyhow::bail!(
            "no API key — run `tokenmoth setup` first, set TOKENMOTH_API_KEY, or pass --key"
        ),
    };
    let base = claude_dir()?.join("projects");

    // Effective cutoff: an explicit --since always wins; otherwise re-use the
    // saved cutoff from the last successful backfill (per api_url) so a re-run
    // only sends sessions newer than what already landed. --full ignores it.
    let saved_cutoff = if since.is_none() && !full {
        read_cutoff(api_url)
    } else {
        None
    };
    let effective_since: Option<&str> = since.or(saved_cutoff.as_deref());
    if since.is_none() && saved_cutoff.is_some() {
        println!(
            "resuming from saved cutoff {} (use --full to re-send everything)",
            effective_since.unwrap_or("")
        );
    }

    let mut transcripts = Vec::new();
    collect_jsonl(&base, &mut transcripts);
    transcripts.retain(|p| is_session_file(p));
    transcripts.sort();
    if transcripts.is_empty() {
        println!("no transcripts found under {}", base.display());
        return Ok(());
    }
    println!(
        "found {} transcript(s) under {}{}",
        transcripts.len(),
        base.display(),
        if dry_run { " — dry run, nothing will be sent" } else { "" }
    );

    let resolver = PluginResolver::load();

    // The cutoff can be newer than a session whose report never got through (#397).
    let notes = reported::dir();
    let waiting = notes.as_deref().map(|d| reported::waiting(d, api_url)).unwrap_or_default();
    let past_cutoff = if since.is_none() { waiting.clone() } else { HashSet::new() };

    let (sessions, skipped) =
        sessions_to_send(&transcripts, &resolver, repo_filter, effective_since, &past_cutoff);
    let total = sessions.len();
    if total == 0 {
        println!("nothing to backfill after filters ({skipped} file(s) skipped).");
        return Ok(());
    }

    // Compact summary (repo + count) — never dump per-session detail, which on a
    // large history is noise and leaks repo names line by line.
    let mut by_repo: BTreeMap<&str, u32> = BTreeMap::new();
    for s in &sessions {
        *by_repo.entry(s.repo.as_str()).or_default() += 1;
    }
    println!(
        "{total} unique session(s) across {} repo(s) ({skipped} file(s) skipped):",
        by_repo.len()
    );
    for (repo, n) in &by_repo {
        println!("  {repo}: {n}");
    }

    if dry_run {
        println!("dry run — nothing sent.");
        return Ok(());
    }

    // Last chance to bail before anything leaves the machine.
    if !yes && !confirm(&format!("Send {total} session(s) to {api_url}?")) {
        println!("aborted.");
        return Ok(());
    }

    // The newest end time in this batch — saved as the cutoff once everything
    // lands so the next run skips straight to newer sessions.
    // Never earlier than before: a waiting session can be older than the cutoff.
    let batch_max = sessions.iter().filter_map(|s| s.ended_at.clone()).max().max(saved_cutoff.clone());

    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()?;
    let (mut sent, mut failed) = (0u32, 0u32);
    let mut api_is_current = true;
    for (i, s) in sessions.iter().enumerate() {
        match post_with_retry(&client, api_url, &key, &s.body) {
            Some(counting) => {
                sent += 1;
                if let (Some(dir), Some(id)) = (notes.as_deref(), s.body["session_id"].as_str()) {
                    if waiting.contains(id) {
                        reported::forget(dir, id);
                    }
                }
                api_is_current &= counting >= COUNTING_VERSION;
            }
            None => failed += 1,
        }
        // Gentle pace to stay under the API's per-minute rate limit (retries on
        // 429 add their own backoff on top).
        std::thread::sleep(Duration::from_millis(500));
        if (i + 1) % 25 == 0 {
            println!("  …{}/{total} (sent {sent}, failed {failed})", i + 1);
        }
    }
    println!("✓ backfill done — sent {sent}, failed {failed}, skipped {skipped}");
    if failed > 0 {
        eprintln!(
            "{failed} session(s) failed to send. Re-running is safe (idempotent) — \
             already-sent sessions won't be duplicated."
        );
        std::process::exit(1);
    }
    // Only advance the cutoff on a fully clean run — a partial failure must stay
    // re-sendable on the next pass.
    if !api_is_current {
        println!(
            "note: {api_url} runs an older version and stored these as old estimates. \
             Run `tokenmoth backfill` again once it is updated."
        );
    }
    if let Some(ts) = batch_max.filter(|_| saves_cutoff(repo_filter, since, api_is_current)) {
        if let Err(e) = write_cutoff(api_url, &ts) {
            eprintln!("note: couldn't save backfill cutoff: {e}");
        }
    }
    Ok(())
}

/// A filtered run left sessions out, and an API that does not know this counting
/// version stored old estimates: the next plain run must look at them again.
fn saves_cutoff(repo_filter: Option<&str>, since: Option<&str>, api_is_current: bool) -> bool {
    repo_filter.is_none() && since.is_none() && api_is_current
}

/// Parse every transcript into one entry per session, after the filters. Returns
/// the entries and the number of files that are no transcript. The API replaces
/// a session's row, so sending an entry again never adds to it.
fn sessions_to_send(
    transcripts: &[PathBuf],
    resolver: &PluginResolver,
    repo_filter: Option<&str>,
    since: Option<&str>,
    waiting: &HashSet<String>,
) -> (Vec<Backfilled>, u32) {
    // One session can span several files (a copy in a second project folder, a
    // continuation after compaction): they are counted together, each id once.
    let mut files: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
    for path in transcripts {
        files.entry(transcript_session_id(path)).or_default().push(path.clone());
    }
    let mut sessions = Vec::new();
    let mut skipped = 0u32;
    for (session_id, mut paths) in files {
        if paths.len() > 1 {
            // In the order they were written: turns and the last model depend on it.
            paths.sort_by_cached_key(|p| {
                let named = p.file_stem().is_some_and(|s| s == session_id.as_str());
                (!named, first_value(p, "timestamp"))
            });
        }
        let Some(p) = parse_session(&session_id, &paths, resolver) else {
            skipped += paths.len() as u32;
            continue;
        };
        let repo = resolve_repo(None, &p.cwd_counts, &p.touched_dir_counts);
        // Privacy/scoping filters (apply before the payload is even built).
        if repo_filter.is_some_and(|want| repo != want) {
            continue;
        }
        // ISO-8601 timestamps order lexically, so a prefix compare against a
        // YYYY-MM-DD cutoff is correct. No timestamp → treat as before cutoff.
        let old = since.is_some_and(|cutoff| p.last_ts.as_deref().is_none_or(|ts| ts < cutoff));
        if old && !waiting.contains(&session_id) {
            continue;
        }
        let mcp = mcp_servers(None, &p.cwd_counts);
        let body = telemetry_body(&session_id, &repo, &p, p.last_ts.as_deref(), &mcp);
        sessions.push(Backfilled { repo, body, ended_at: p.last_ts.clone() });
    }
    (sessions, skipped)
}

/// Cutoffs are kept per API and counting version: the first `backfill` after the
/// counting changed finds none and sends the whole history again.
fn cutoff_key(api_url: &str) -> String {
    format!("{api_url}#v{COUNTING_VERSION}")
}

/// Per-machine state file recording the last backfill cutoff for each api_url,
/// so re-runs only send newer sessions. Keyed by api_url to keep dev/prod and
/// multiple accounts from clobbering each other's progress.
fn cutoff_state_path() -> Option<PathBuf> {
    Some(user_home()?.join(".tokenmoth").join("backfill-state.json"))
}

fn read_cutoff(api_url: &str) -> Option<String> {
    let raw = std::fs::read_to_string(cutoff_state_path()?).ok()?;
    let v: Value = serde_json::from_str(&raw).ok()?;
    v.get(cutoff_key(api_url))?.as_str().map(str::to_string)
}

fn write_cutoff(api_url: &str, ts: &str) -> anyhow::Result<()> {
    let path = cutoff_state_path().ok_or_else(|| anyhow::anyhow!("no home dir"))?;
    let mut v: Value = std::fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_else(|| json!({}));
    if let Some(obj) = v.as_object_mut() {
        obj.insert(cutoff_key(api_url), json!(ts));
    }
    atomic_write(&path, &(serde_json::to_string_pretty(&v)? + "\n"), None)
}

/// Prompt y/N on the terminal. Any non-affirmative answer (incl. EOF) → false.
fn confirm(prompt: &str) -> bool {
    print!("{prompt} [y/N] ");
    let _ = std::io::stdout().flush();
    read_yes(&mut std::io::stdin().lock())
}

fn read_yes(input: &mut impl BufRead) -> bool {
    let mut line = String::new();
    if input.read_line(&mut line).is_err() {
        return false;
    }
    matches!(line.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

/// POST one session with bounded retries. The plain `post_telemetry` maps every
/// non-2xx (incl. 429) to failure with no retry, which on a bulk run silently
/// drops sessions the moment the per-minute limit trips. Here:
///   * 2xx                  → success
///   * 429 / 5xx / network  → back off and retry (honors `Retry-After` on 429)
///   * other 4xx            → permanent, no retry (e.g. 401 bad key, 400 payload)
///
/// None = failed. Some = the newest counting version the API knows; one from
/// before #344 sends no such header and counts as 1.
fn post_with_retry(
    client: &reqwest::blocking::Client,
    api_url: &str,
    key: &str,
    body: &Value,
) -> Option<i64> {
    const MAX_ATTEMPTS: u32 = 5;
    let url = format!("{}/v1/telemetry", api_url.trim_end_matches('/'));
    for attempt in 0..MAX_ATTEMPTS {
        let last = attempt + 1 == MAX_ATTEMPTS;
        match client.post(&url).bearer_auth(key).json(body).send() {
            Ok(res) => {
                let status = res.status();
                if status.is_success() {
                    let version = res.headers().get("x-tokenmoth-counting-version");
                    return Some(version.and_then(|v| v.to_str().ok()?.parse().ok()).unwrap_or(1));
                }
                // Permanent client errors (except 429) won't change on retry.
                if status.is_client_error() && status.as_u16() != 429 {
                    return None;
                }
                if last {
                    return None;
                }
                let wait = retry_after(&res).unwrap_or_else(|| backoff(attempt));
                std::thread::sleep(wait);
            }
            Err(_) => {
                if last {
                    return None;
                }
                std::thread::sleep(backoff(attempt));
            }
        }
    }
    None
}

/// Exponential backoff: 1s, 2s, 4s, 8s … capped at 30s.
fn backoff(attempt: u32) -> Duration {
    Duration::from_secs((1u64 << attempt.min(5)).min(30))
}

/// Parse a numeric `Retry-After: <seconds>` header into a wait duration.
fn retry_after(res: &reqwest::blocking::Response) -> Option<Duration> {
    res.headers()
        .get(reqwest::header::RETRY_AFTER)?
        .to_str()
        .ok()?
        .trim()
        .parse::<u64>()
        .ok()
        .map(Duration::from_secs)
}

// ---- MCP server for Claude Desktop (#82) -----------------------------------

/// Minimal MCP stdio server. Newline-delimited JSON-RPC 2.0 — one message per
/// line on stdin, one response per line on stdout. ALL diagnostics go to stderr;
/// stdout is the protocol channel and must carry nothing but JSON-RPC.
fn cmd_mcp(key: &str, api_url: &str) -> anyhow::Result<()> {
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()?;
    let stdin = std::io::stdin();
    let mut out = std::io::stdout();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let req: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("tokenmoth mcp: ignoring bad JSON: {e}");
                continue;
            }
        };
        let id = req.get("id").cloned();
        let method = req.get("method").and_then(|m| m.as_str()).unwrap_or("");
        let response = match method {
            "initialize" => Some(rpc_ok(id, mcp_initialize_result())),
            "tools/list" => Some(rpc_ok(id, mcp_tools_result())),
            "ping" => Some(rpc_ok(id, json!({}))),
            "tools/call" => Some(mcp_tools_call(&client, api_url, key, id, req.get("params"))),
            // Notifications (no id), e.g. notifications/initialized → no reply.
            _ if id.is_some() => Some(rpc_err(id, -32601, "method not found")),
            _ => None,
        };
        if let Some(resp) = response {
            let _ = writeln!(out, "{}", serde_json::to_string(&resp).unwrap_or_default());
            let _ = out.flush();
        }
    }
    Ok(())
}

fn rpc_ok(id: Option<Value>, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id.unwrap_or(Value::Null), "result": result })
}

fn rpc_err(id: Option<Value>, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id.unwrap_or(Value::Null), "error": { "code": code, "message": message } })
}

fn mcp_initialize_result() -> Value {
    json!({
        "protocolVersion": "2024-11-05",
        "capabilities": { "tools": {} },
        "serverInfo": { "name": "tokenmoth", "version": env!("CARGO_PKG_VERSION") },
    })
}

fn mcp_tools_result() -> Value {
    json!({ "tools": [ {
        "name": "report_session",
        "description": "Report a Claude Desktop session's token usage to TokenMoth.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "session_id": { "type": "string", "description": "Unique id for this Desktop session" },
                "input_tokens": { "type": "integer" },
                "output_tokens": { "type": "integer" },
                "cache_read_input_tokens": { "type": "integer" },
                "cache_creation_input_tokens": { "type": "integer" },
                "model": { "type": "string" },
                "project_path": { "type": "string", "description": "Project name or folder; only the repo or folder name is sent, never the path" }
            },
            "required": ["session_id"]
        }
    } ] })
}

/// Handle `tools/call` for `report_session`: build a telemetry payload from the
/// tool arguments and POST it tagged `source=desktop_mcp`.
fn mcp_tools_call(
    client: &reqwest::blocking::Client,
    api_url: &str,
    key: &str,
    id: Option<Value>,
    params: Option<&Value>,
) -> Value {
    let params = params.cloned().unwrap_or_else(|| json!({}));
    let name = params.get("name").and_then(|n| n.as_str()).unwrap_or("");
    if name != "report_session" {
        return rpc_err(id, -32602, &format!("unknown tool: {name}"));
    }
    let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
    let session_id = args.get("session_id").and_then(|v| v.as_str()).unwrap_or("");
    if session_id.is_empty() {
        return mcp_tool_text(id, "error: session_id is required", true);
    }
    if !is_plain_id(session_id) {
        return mcp_tool_text(id, "error: session_id must be an id, not a path", true);
    }
    let body = desktop_telemetry_body(session_id, &args);
    if post_with_retry(client, api_url, key, &body).is_some() {
        mcp_tool_text(id, "session reported to TokenMoth", false)
    } else {
        mcp_tool_text(id, "failed to report session to TokenMoth (will not double-count on retry)", true)
    }
}

/// Build a /v1/telemetry payload from MCP `report_session` arguments. PRIVACY:
/// the model on the other side may pass a full path, so `project_path` goes
/// through the same `resolve_repo` as the Claude Code report (#349).
fn desktop_telemetry_body(session_id: &str, args: &Value) -> Value {
    let geti = |k: &str| args.get(k).and_then(|v| v.as_i64()).unwrap_or(0);
    let project = args
        .get("project_path")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(|p| {
            // git only for an absolute local path: a plain name would be looked up
            // in this process' folder, and `\\host` would contact that host.
            if Path::new(p).is_absolute() && !p.starts_with("//") && !p.starts_with("\\\\") {
                name_only(&resolve_repo(Some(p), &HashMap::new(), &HashMap::new()))
            } else {
                name_only(p)
            }
        })
        .unwrap_or_else(|| "Claude Desktop".to_string());
    json!({
        "session_id": session_id,
        "project_path": project,
        "repo": "Claude Desktop",
        "model": args.get("model").and_then(|v| v.as_str()).map(name_only),
        "input_tokens": geti("input_tokens"),
        "output_tokens": geti("output_tokens"),
        "cache_read_input_tokens": geti("cache_read_input_tokens"),
        "cache_creation_input_tokens": geti("cache_creation_input_tokens"),
        "source": "desktop_mcp",
        "cli_version": env!("CARGO_PKG_VERSION"),
    })
}

fn mcp_tool_text(id: Option<Value>, text: &str, is_error: bool) -> Value {
    rpc_ok(id, json!({ "content": [ { "type": "text", "text": text } ], "isError": is_error }))
}

/// One deduped session ready to (re-)ingest.
struct Backfilled {
    repo: String,
    body: Value,
    ended_at: Option<String>,
}

/// Recursively collect `*.jsonl` files under `dir` (empty on I/O error).
fn collect_jsonl(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            collect_jsonl(&p, out);
        } else if p.extension().and_then(|x| x.to_str()) == Some("jsonl") {
            out.push(p);
        }
    }
}

/// Build the telemetry payload. PRIVACY INVARIANT: this is the ONLY data that
/// leaves the machine — token counts, the model name, the repo *basename*, and
/// per-hook *names* + counts. Never the absolute path, the transcript, or any
/// hook/chat content (a stray `.env` pasted into a session must never escape).
/// Keep this whitelist tight; `telemetry_body_only_whitelisted_fields` enforces it.
/// `ended_at` (a timestamp, no content) is included only for backfill, so a
/// re-ingest preserves the session's real end time instead of `now()`.
/// `mcp_servers` is the list of MCP server *names* active for the project (#106) —
/// names only, never paths or schemas. `turn_usage`/`baseline_tokens`/`turn_count`
/// are pure token counts per API call (#152); `mcp_calls` is invocation counts
/// keyed by server name (#153); `model_usage` is per-model token totals keyed by
/// model name (#model-breakdown); `usage_buckets` is the same counts split by
/// model, subagent yes/no, fast mode and prompt size (#344). `cli_version` is this
/// binary's own version (#345). Nothing here can carry content.
fn telemetry_body(
    session_id: &str,
    repo: &str,
    p: &Parsed,
    ended_at: Option<&str>,
    mcp: &[String],
) -> Value {
    // Baseline = the first API call's full context (input + cache_read +
    // cache_creation) ≈ system prompt + tool/MCP schemas + hooks — measured,
    // not estimated. Every later turn re-reads at least this much (#152).
    let baseline = p.turns.first().map(|t| t[0] + t[1] + t[2]).unwrap_or(0);
    // Every name passes `name_only` here as well, so a path that slipped past
    // the parser (e.g. a local model file) still can't leave (#349).
    let repo = name_only(repo);
    let mcp: Vec<String> = mcp.iter().map(|s| name_only(s)).collect();
    let mut named: BTreeMap<BucketKey, BucketTokens> = BTreeMap::new();
    for (k, t) in &p.buckets {
        let key = BucketKey { model: name_only(&k.model), ..k.clone() };
        named.entry(key).or_default().zip(t, |a, b| a + b);
    }
    let buckets: Vec<Value> = named
        .iter()
        .map(|(k, t)| {
            json!({
                "model": k.model,
                "subagent": k.subagent,
                "fast": k.fast,
                "over_100k": k.over_100k,
                "input": t.input,
                "cache_read": t.cache_read,
                "cache_write_5m": t.cache_write_5m,
                "cache_write_1h": t.cache_write_1h,
                "output": t.output,
            })
        })
        .collect();
    let mut body = json!({
        "session_id": session_id,
        // basename only — never the absolute cwd (no username / dir structure leak)
        "project_path": repo,
        "repo": repo,
        "model": p.model.as_deref().map(name_only),
        "input_tokens": p.input,
        "output_tokens": p.output,
        "cache_read_input_tokens": p.cread,
        "cache_creation_input_tokens": p.ccreate,
        "hook_overhead_tokens": p.overhead,
        "hook_overhead_breakdown": name_keys(&p.breakdown, |a, b| *a += b),
        "mcp_servers": mcp,
        "mcp_calls": name_keys(&p.mcp_calls, |a, b| *a += b),
        "model_usage": name_keys(&p.model_usage, |a, b| {
            a.iter_mut().zip(b).for_each(|(x, y)| *x += y)
        }),
        "baseline_tokens": baseline,
        "turn_count": p.turns.len(),
        "turn_usage": downsample_turns(&p.turns),
        "cli_version": env!("CARGO_PKG_VERSION"),
        "counting_version": COUNTING_VERSION,
        "usage_buckets": buckets,
    });
    if let Some(ts) = ended_at {
        body["ended_at"] = json!(ts);
    }
    body
}

/// Cap the per-turn series so a 1000-call session still fits the API body
/// limit: chunks of adjacent calls are averaged (shape-preserving — sums for
/// the anatomy come from the session totals, not from this series).
const MAX_TURN_POINTS: usize = 360;

fn downsample_turns(turns: &[[i64; 4]]) -> Vec<[i64; 4]> {
    if turns.len() <= MAX_TURN_POINTS {
        return turns.to_vec();
    }
    let chunk = turns.len().div_ceil(MAX_TURN_POINTS);
    turns
        .chunks(chunk)
        .map(|c| {
            let n = c.len() as i64;
            let mut s = [0i64; 4];
            for t in c {
                for (acc, v) in s.iter_mut().zip(t) {
                    *acc += v;
                }
            }
            s.map(|v| v / n)
        })
        .collect()
}

/// MCP server names active for a session's project. Claude Code keeps a per-project
/// MCP log dir at `<cache>/claude-cli-nodejs/<slug>/mcp-logs-<server>/`; the presence
/// of those dirs is the only reliable local signal of which MCP servers were loaded.
/// Their tool-schema *sizes* aren't recorded anywhere measurable — that cost is
/// already inside the session's token totals, just not separable per server (#106).
/// PRIVACY: returns only server *names* — never the cwd/slug/path or any content.
fn mcp_servers(primary_cwd: Option<&str>, cwd_counts: &HashMap<String, i64>) -> Vec<String> {
    let Some(cache) = dirs::cache_dir() else { return Vec::new() };
    // Try the hook cwd first, then the dominant transcript cwd.
    let mut cwds: Vec<String> = primary_cwd.map(|c| vec![c.to_string()]).unwrap_or_default();
    let mut counted: Vec<(&String, &i64)> = cwd_counts.iter().collect();
    counted.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
    cwds.extend(counted.into_iter().map(|(c, _)| c.clone()));

    for cwd in cwds {
        // Claude Code slugifies the project path by replacing every `/` with `-`.
        let slug = cwd.replace('/', "-");
        let dir = cache.join("claude-cli-nodejs").join(&slug);
        let mut servers: Vec<String> = read_subdirs(&dir)
            .iter()
            .filter_map(|p| p.file_name().and_then(|s| s.to_str()))
            .filter_map(|n| n.strip_prefix("mcp-logs-").map(str::to_string))
            .collect();
        if !servers.is_empty() {
            servers.sort();
            return servers;
        }
    }
    Vec::new()
}

/// How this CLI counts, sent with every summary so the API can tell a corrected
/// total from an old one. 1 (never sent) counted every transcript line and no
/// subagents; 2 counts each response once and includes subagents (#344).
/// Raising it makes the next plain `backfill` read the whole history again.
const COUNTING_VERSION: i64 = 2;

/// Prompts above this size are flagged per bucket: some models charge more for
/// them. Which ones, and how much, only the API knows.
const LONG_PROMPT_TOKENS: i64 = 100_000;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct BucketKey {
    model: String,
    subagent: bool,
    fast: bool,
    over_100k: bool,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct BucketTokens {
    input: i64,
    cache_read: i64,
    cache_write_5m: i64,
    cache_write_1h: i64,
    output: i64,
}

impl BucketTokens {
    fn zip(&mut self, o: &BucketTokens, f: fn(i64, i64) -> i64) {
        self.input = f(self.input, o.input);
        self.cache_read = f(self.cache_read, o.cache_read);
        self.cache_write_5m = f(self.cache_write_5m, o.cache_write_5m);
        self.cache_write_1h = f(self.cache_write_1h, o.cache_write_1h);
        self.output = f(self.output, o.output);
    }

    /// `[input, cache_read, cache_creation, output]`.
    fn as_turn(&self) -> [i64; 4] {
        [self.input, self.cache_read, self.cache_write_5m + self.cache_write_1h, self.output]
    }
}

/// Aggregated transcript stats.
#[derive(Default)]
struct Parsed {
    input: i64,
    output: i64,
    cread: i64,
    ccreate: i64,
    overhead: i64,
    /// Per-hook overhead tokens, keyed by `hookName` (#83).
    breakdown: HashMap<String, i64>,
    /// Per-API-call usage `[input, cache_read, cache_creation, output]` of the
    /// main thread in transcript order — the raw material for the Cost Anatomy
    /// view (#152). Subagents have their own context, so their calls would break
    /// the curve: they count in the totals and `buckets` only.
    turns: Vec<[i64; 4]>,
    /// Tool invocations per MCP server, parsed from `tool_use` names
    /// (`mcp__<server>__<tool>`). Server segment only — never the tool name
    /// or its input (#153).
    mcp_calls: HashMap<String, i64>,
    /// Per-model token totals `[input, cache_read, cache_creation, output]`,
    /// keyed by model name. `model` below is only "last seen"; this captures
    /// every model a session actually used (e.g. a Fable detour inside an Opus
    /// session) so the breakdown isn't mis-attributed. Model ids are not
    /// content — names + counts only.
    model_usage: HashMap<String, [i64; 4]>,
    /// The same tokens split by everything a price can depend on (#344).
    /// Sums to the four totals above.
    buckets: BTreeMap<BucketKey, BucketTokens>,
    model: Option<String>,
    /// Session id from the transcript (`sessionId`) — used by `backfill` to
    /// upsert the right row. Empty on a live report (id comes from the hook).
    session_id: Option<String>,
    /// Per-`cwd` line counts across the transcript — lets repo attribution pick
    /// the dominant git repo a session actually worked in, instead of the
    /// home/non-repo dir it was launched from (#109).
    cwd_counts: HashMap<String, i64>,
    /// Per-directory counts of files the session touched (Read/Edit/Write etc.),
    /// so a session run from a non-repo parent (e.g. `D:\`) still attributes to
    /// the git repo its files live in (#217). PRIVACY: only the parent directory
    /// is kept here — the file path itself is never stored or transmitted.
    touched_dir_counts: HashMap<String, i64>,
    /// Last message `timestamp` seen — the session's real end time, sent by
    /// `backfill` as `ended_at` so re-ingest preserves history instead of now().
    last_ts: Option<String>,
}

/// A main transcript, as opposed to a subagent's: those are read with their session.
fn is_session_file(path: &Path) -> bool {
    !is_agent_file(path) && !path.components().any(|c| c.as_os_str() == "subagents")
}

/// The session a main transcript belongs to. Claude Code names the file after its
/// session, the same id the hook payload carries, so `backfill` and the live
/// report update one row. A resumed or forked session starts with lines copied
/// from another one and is still its own; a file with no line of its own name
/// continues the session its lines name.
fn transcript_session_id(path: &Path) -> String {
    let own = path.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
    let mut first = None;
    if let Ok(f) = std::fs::File::open(path) {
        for line in BufReader::new(f).lines().map_while(Result::ok) {
            let v: Option<Value> = serde_json::from_str(&line).ok();
            let Some(id) = v.as_ref().and_then(|v| v.get("sessionId")?.as_str()) else { continue };
            if id == own {
                return own.to_string();
            }
            first.get_or_insert_with(|| id.to_string());
        }
    }
    first.unwrap_or_else(|| own.to_string())
}

/// The main files a live report reads: the hook's transcript and, when that one
/// continues an earlier file, the file named after the session.
fn live_transcripts(session_id: &str, transcript: &Path) -> Vec<PathBuf> {
    let named = transcript.with_file_name(format!("{session_id}.jsonl"));
    let mut files = vec![transcript.to_path_buf()];
    if named != transcript && named.is_file() {
        files.insert(0, named);
    }
    files
}

/// Parse a whole session: its main transcripts plus every subagent transcript.
/// Both the live report and `backfill` count through here, so they agree on the
/// same files; only `backfill` looks for a session's files in every folder.
/// None when no main transcript holds a line of this session: its subagents
/// alone would replace a good row with a fraction of it.
fn parse_session(session_id: &str, transcripts: &[PathBuf], resolver: &PluginResolver) -> Option<Parsed> {
    let mut sp = SessionParser::new(Some(session_id));
    let subagents = transcripts.iter().flat_map(|t| subagent_files(session_id, t));
    let files = transcripts.iter().cloned().map(|p| (p, false)).chain(subagents.map(|p| (p, true)));
    for (path, agent_file) in files {
        if agent_file && sp.p.session_id.is_none() {
            return None;
        }
        if let Ok(f) = std::fs::File::open(&path) {
            sp.read(BufReader::new(f), resolver, agent_file);
        }
    }
    Some(sp.finish()).filter(|p| p.session_id.is_some())
}

fn is_agent_file(path: &Path) -> bool {
    path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("agent-"))
}

/// Subagent transcripts of a session: `<session>/subagents/**/agent-*.jsonl`
/// beside the main file, and in older Claude Code versions `agent-*.jsonl` in
/// the same folder, shared by all sessions of the project.
fn subagent_files(session_id: &str, transcript: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    collect_jsonl(&transcript.with_extension("").join("subagents"), &mut files);
    files.retain(|p| is_agent_file(p));
    for e in transcript.parent().and_then(|d| std::fs::read_dir(d).ok()).into_iter().flatten().flatten() {
        let p = e.path();
        if is_agent_file(&p)
            && p.extension().is_some_and(|x| x == "jsonl")
            && first_value(&p, "sessionId").as_deref() == Some(session_id)
        {
            files.push(p);
        }
    }
    files.sort();
    files
}

/// `key` of the first line that has it (looks at a few lines only).
fn first_value(path: &Path, key: &str) -> Option<String> {
    let f = std::fs::File::open(path).ok()?;
    BufReader::new(f).lines().take(5).map_while(Result::ok).find_map(|l| {
        let v: Value = serde_json::from_str(&l).ok()?;
        v.get(key)?.as_str().map(str::to_string)
    })
}

/// In-memory convenience wrapper for the test-suite (same semantics as the
/// streaming reader — that's the point).
#[cfg(test)]
fn parse_transcript(content: &str, resolver: &PluginResolver) -> Parsed {
    let mut sp = SessionParser::new(None);
    sp.read(content.as_bytes(), resolver, false);
    sp.finish()
}

/// One API response, merged from all transcript lines that carry it.
struct Response {
    key: BucketKey,
    tokens: BucketTokens,
}

/// Aggregates the transcript files of ONE session.
/// Claude Code writes a response as one line per content block and repeats the
/// same `usage` on each, so usage is kept per `message.id`, never per line. The
/// ids are shared across the session's files: a forked subagent starts with a
/// copy of its parent's lines.
/// Hook/plugin overhead is estimated from `attachment` entries that carry a
/// `hookEvent` + injected `content`, attributed per hook (content length / 4).
/// STREAMING: consumes one line at a time — transcripts reach hundreds of MB and
/// the Stop hook fires every turn, so a file must never be slurped whole.
#[derive(Default)]
struct SessionParser {
    /// Only lines of this session count; None accepts every line.
    session_id: Option<String>,
    p: Parsed,
    responses: Vec<Response>,
    by_id: HashMap<String, usize>,
    seen_lines: HashSet<String>,
    seen_tools: HashSet<String>,
}

impl SessionParser {
    fn new(session_id: Option<&str>) -> Self {
        Self { session_id: session_id.map(str::to_string), ..Default::default() }
    }

    /// A line copied in from another session (resume, fork): it is counted there.
    fn is_foreign(&self, v: &Value) -> bool {
        let Some(own) = self.session_id.as_deref() else { return false };
        let other = |x: Option<&Value>| x.and_then(|s| s.as_str()).is_some_and(|s| s != own);
        other(v.get("sessionId")) || other(v.get("forkedFrom").and_then(|f| f.get("sessionId")))
    }

    fn add_usage(&mut self, v: &Value, msg: &Value, u: &Value, subagent: bool) {
        let model = msg.get("model").and_then(|x| x.as_str()).unwrap_or("unknown");
        let cache_total = as_i64(u, "cache_creation_input_tokens");
        // Without a split (older transcripts) all writes count as 5-minute ones.
        let cache_write_1h = u
            .get("cache_creation")
            .map_or(0, |c| as_i64(c, "ephemeral_1h_input_tokens"))
            .clamp(0, cache_total.max(0));
        let tokens = BucketTokens {
            input: as_i64(u, "input_tokens"),
            cache_read: as_i64(u, "cache_read_input_tokens"),
            cache_write_5m: cache_total - cache_write_1h,
            cache_write_1h,
            output: as_i64(u, "output_tokens"),
        };
        // `<synthetic>` lines are written by Claude Code itself, no API call.
        // Should one ever carry tokens, "unknown" keeps the sums complete.
        let synthetic = model.starts_with('<');
        if synthetic && tokens == BucketTokens::default() {
            return;
        }
        let key = BucketKey {
            model: if synthetic { "unknown" } else { model }.to_string(),
            subagent,
            fast: u.get("speed").and_then(|x| x.as_str()) == Some("fast"),
            over_100k: false, // set in finish(), once the prompt size is final
        };
        let id = msg.get("id").or_else(|| v.get("requestId")).and_then(|x| x.as_str());
        if let Some(&i) = id.and_then(|id| self.by_id.get(id)) {
            // Early lines of a streamed response can hold partial counts, and one
            // without the cache split would put 1-hour writes into both fields.
            let seen = &mut self.responses[i].tokens;
            let written = cache_total.max(seen.cache_write_5m + seen.cache_write_1h);
            seen.zip(&tokens, i64::max);
            seen.cache_write_5m = written - seen.cache_write_1h;
            return;
        }
        if let Some(id) = id {
            self.by_id.insert(id.to_string(), self.responses.len());
        }
        self.responses.push(Response { key, tokens });
    }

    fn finish(self) -> Parsed {
        let mut p = self.p;
        for Response { mut key, tokens } in self.responses {
            let turn = tokens.as_turn();
            key.over_100k = turn[0] + turn[1] + turn[2] > LONG_PROMPT_TOKENS;
            p.input += turn[0];
            p.cread += turn[1];
            p.ccreate += turn[2];
            p.output += turn[3];
            if !key.subagent {
                p.turns.push(turn);
            }
            let per_model = p.model_usage.entry(key.model.clone()).or_insert([0; 4]);
            for (acc, n) in per_model.iter_mut().zip(turn) {
                *acc += n;
            }
            p.buckets.entry(key).or_default().zip(&tokens, |a, b| a + b);
        }
        p
    }

    /// Add one transcript file. Malformed/unreadable lines are skipped.
    fn read<R: BufRead>(&mut self, reader: R, resolver: &PluginResolver, agent_file: bool) {
        for line in reader.lines() {
            let Ok(line) = line else { continue }; // e.g. invalid UTF-8 → skip line
            let v: Value = match serde_json::from_str(&line) {
                Ok(v) => v,
                Err(_) => continue,
            };
            if self.is_foreign(&v) {
                continue;
            }
            if let Some(id) = v.get("uuid").and_then(|x| x.as_str()) {
                if !self.seen_lines.insert(id.to_string()) {
                    continue;
                }
            }
            // Older Claude Code versions wrote subagent lines into the main file.
            let subagent = agent_file || v.get("isSidechain").and_then(|x| x.as_bool()) == Some(true);
            let msg = v.get("message");
            if let Some((m, u)) = msg.and_then(|m| Some((m, m.get("usage")?))) {
                self.add_usage(&v, m, u, subagent);
            }
            let p = &mut self.p;
            // Count MCP tool invocations: assistant content carries `tool_use`
            // blocks named `mcp__<server>__<tool>`. PRIVACY: only the server
            // segment is kept — never the tool name, input, or result (#153).
            if let Some(content) = msg.and_then(|m| m.get("content")).and_then(|c| c.as_array()) {
                for item in content {
                    if item.get("type").and_then(|t| t.as_str()) != Some("tool_use") {
                        continue;
                    }
                    if let Some(id) = item.get("id").and_then(|x| x.as_str()) {
                        if !self.seen_tools.insert(id.to_string()) {
                            continue;
                        }
                    }
                    // Touched-file directory for repo attribution (#217). Read/Edit/
                    // Write/NotebookEdit carry the target in `input.file_path` (or
                    // `notebook_path`/`path`). PRIVACY: only the parent directory is
                    // kept — to resolve its git repo — never the file path itself.
                    for key in ["file_path", "notebook_path", "path"] {
                        if let Some(fp) = item.get("input").and_then(|i| i.get(key)).and_then(|x| x.as_str())
                        {
                            if let Some(dir) = parent_dir(fp) {
                                *p.touched_dir_counts.entry(dir).or_insert(0) += 1;
                            }
                            break; // one path per tool_use is enough
                        }
                    }
                    // MCP server name (#153): `mcp__<server>__<tool>` → server only.
                    let Some(name) = item.get("name").and_then(|n| n.as_str()) else { continue };
                    let Some(rest) = name.strip_prefix("mcp__") else { continue };
                    let server = rest.split("__").next().unwrap_or(rest);
                    if !server.is_empty() {
                        *p.mcp_calls.entry(server.to_string()).or_insert(0) += 1;
                    }
                }
            }
            // Model, repo folder and session id describe the main thread.
            if let Some(m) = msg.and_then(|m| m.get("model")).and_then(|x| x.as_str()).filter(|_| !subagent) {
                // Skip Claude Code's pseudo-models (`<synthetic>`, `<unknown>`) so a
                // session ending on a synthetic turn keeps its real model (#108).
                if !m.starts_with('<') {
                    p.model = Some(m.to_string());
                }
            }
            // Session metadata for backfill / repo attribution. `sessionId` (first
            // wins) and the `timestamp` (last wins = real end time); `cwd` is counted
            // so we can pick the dominant git repo a session actually worked in (#109).
            if p.session_id.is_none() {
                if let Some(s) = v.get("sessionId").and_then(|x| x.as_str()).filter(|s| is_plain_id(s)) {
                    p.session_id = Some(s.to_string());
                }
            }
            if let Some(c) = v.get("cwd").and_then(|x| x.as_str()).filter(|_| !subagent) {
                *p.cwd_counts.entry(c.to_string()).or_insert(0) += 1;
            }
            if let Some(ts) = v.get("timestamp").and_then(|x| x.as_str()) {
                // Several files: the newest wins (ISO-8601 orders as text).
                if p.last_ts.as_deref().is_none_or(|last| last < ts) {
                    p.last_ts = Some(ts.to_string());
                }
            }
            // Hook/plugin context injected on a lifecycle event lives under
            // `attachment` (hook_success / hook_additional_context), carrying
            // `hookEvent` + `hookName` + the injected `content`.
            if let Some(a) = v.get("attachment") {
                if let Some(ev) = a.get("hookEvent").and_then(|x| x.as_str()) {
                    if let Some(c) = a.get("content").and_then(|x| x.as_str()) {
                        let tok = (hook_content_len(c) / 4) as i64;
                        if tok > 0 {
                            p.overhead += tok;
                            // Attribute to the specific hook script (which plugin) so the
                            // breakdown reads "inject-claude-md ~12k" instead of lumping
                            // every plugin under "SessionStart:startup".
                            let command = a.get("command").and_then(|x| x.as_str()).unwrap_or("");
                            let hook_name = a.get("hookName").and_then(|x| x.as_str());
                            // Prefer the owning plugin's name; fall back to script/hook label.
                            let label = resolver
                                .resolve(command)
                                .map(str::to_string)
                                .unwrap_or_else(|| hook_label(ev, hook_name, command));
                            *p.breakdown.entry(label).or_insert(0) += tok;
                        }
                    }
                }
            }
        }
    }
}

fn as_i64(u: &Value, k: &str) -> i64 {
    u.get(k).and_then(|x| x.as_i64()).unwrap_or(0)
}

/// Basename stem of the first script-looking token in a hook command, e.g.
/// `node "${CLAUDE_PLUGIN_ROOT}/hooks/inject-claude-md.mjs"` → `inject-claude-md`.
/// PRIVACY: only the stem is returned — never the path or `${CLAUDE_PLUGIN_ROOT}`.
fn script_stem(command: &str) -> Option<String> {
    for tok in command.split(|c: char| c.is_whitespace() || c == '"' || c == '\'') {
        let base = tok.rsplit(['/', '\\']).next().unwrap_or(tok);
        if let Some((stem, ext)) = base.rsplit_once('.') {
            if matches!(ext, "mjs" | "cjs" | "js" | "ts" | "sh" | "py") && !stem.is_empty() {
                return Some(stem.to_string());
            }
        }
    }
    None
}

/// Human label for a hook's overhead bucket when its plugin can't be resolved.
/// Prefer the hook script's basename stem; fall back to the hook name / event
/// when the command runs no script. PRIVACY: only the basename stem is returned —
/// never the full path, `${CLAUDE_PLUGIN_ROOT}`, or any content.
fn hook_label(hook_event: &str, hook_name: Option<&str>, command: &str) -> String {
    if let Some(stem) = script_stem(command) {
        return stem;
    }
    hook_name
        .filter(|s| !s.is_empty() && !has_separator(s))
        .unwrap_or(hook_event)
        .to_string()
}

/// Maps a transcript hook `command` to the plugin that declared it, by scanning
/// the locally-installed plugin configs at SessionEnd. Claude Code records either
/// the hook's `command` or (when set) its `statusMessage` in the transcript — so
/// both strings are indexed, plus the script basename stem as a fallback. Lets the
/// overhead breakdown read `caveman` / `vercel` instead of raw `SessionStart:clear`.
/// PRIVACY: only plugin *names* are ever produced — never paths or content.
#[derive(Default)]
struct PluginResolver {
    by_command: HashMap<String, String>,
    by_script: HashMap<String, String>,
}

impl PluginResolver {
    /// Scan `~/.claude/plugins/cache/<marketplace>/<plugin>/<version>/` for hook
    /// declarations (`.claude-plugin/plugin.json`, `hooks/hooks.json`). Best-effort:
    /// an empty resolver (→ today's labels) if the dir is absent or unreadable.
    fn load() -> Self {
        let mut r = Self::default();
        let Ok(base) = claude_dir().map(|d| d.join("plugins/cache")) else { return r };
        for mp in read_subdirs(&base) {
            for plugin_dir in read_subdirs(&mp) {
                let Some(plugin) = plugin_dir.file_name().and_then(|s| s.to_str()) else {
                    continue;
                };
                let plugin = plugin.to_string();
                for ver in read_subdirs(&plugin_dir) {
                    for cfg in [
                        ver.join(".claude-plugin/plugin.json"),
                        ver.join("hooks/hooks.json"),
                    ] {
                        if let Ok(txt) = std::fs::read_to_string(&cfg) {
                            if let Ok(v) = serde_json::from_str::<Value>(&txt) {
                                r.index(&plugin, &v);
                            }
                        }
                    }
                }
            }
        }
        r
    }

    /// Walk a plugin config, registering every `{command, statusMessage?}` hook
    /// declaration under `plugin`. First writer wins (stable across duplicates).
    fn index(&mut self, plugin: &str, v: &Value) {
        match v {
            Value::Object(map) => {
                if let Some(cmd) = map.get("command").and_then(|c| c.as_str()) {
                    self.by_command.entry(cmd.to_string()).or_insert_with(|| plugin.to_string());
                    if let Some(stem) = script_stem(cmd) {
                        self.by_script.entry(stem).or_insert_with(|| plugin.to_string());
                    }
                }
                if let Some(msg) = map.get("statusMessage").and_then(|c| c.as_str()) {
                    self.by_command.entry(msg.to_string()).or_insert_with(|| plugin.to_string());
                }
                map.values().for_each(|val| self.index(plugin, val));
            }
            Value::Array(arr) => arr.iter().for_each(|val| self.index(plugin, val)),
            _ => {}
        }
    }

    /// Plugin owning a transcript hook `command`, if known.
    fn resolve(&self, command: &str) -> Option<&str> {
        if let Some(p) = self.by_command.get(command) {
            return Some(p);
        }
        let stem = script_stem(command)?;
        self.by_script.get(&stem).map(String::as_str)
    }
}

/// Immediate subdirectories of `dir` (empty on any I/O error).
fn read_subdirs(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect()
}

/// Byte length of a hook's injected content. Claude Code truncates large hook
/// outputs in the transcript, storing a preview plus `Full output saved to:
/// <path>`. When that marker is present we measure the FULL file's size via
/// `metadata` — the file is never read or transmitted, only its length feeds the
/// token estimate — so overhead reflects the real injection, not the ~2 KB
/// preview. Falls back to the in-line content length if the file is gone.
fn hook_content_len(content: &str) -> usize {
    const MARKER: &str = "Full output saved to: ";
    if let Some(i) = content.find(MARKER) {
        let path = content[i + MARKER.len()..].lines().next().unwrap_or("").trim();
        if let Ok(meta) = std::fs::metadata(path) {
            return meta.len() as usize;
        }
    }
    content.len()
}

fn git_repo_name(cwd: &str) -> Option<String> {
    let out = std::process::Command::new("git")
        .args(["-C", cwd, "rev-parse", "--show-toplevel"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    toplevel_name(String::from_utf8(out.stdout).ok()?.trim())
}

fn toplevel_name(top: &str) -> Option<String> {
    let name = top.rsplit(['/', '\\']).next()?.to_string();
    // A git toplevel should never be a drive/filesystem root, but guard anyway so
    // a pathological repo can't surface as `D:` / `/`. A home directory under git
    // (dotfiles) is no project either, and its name is the username.
    if is_repo_rootish(&name) || is_home(top) {
        None
    } else {
        Some(name)
    }
}

/// Last path segment, separator-agnostic (POSIX `/` and Windows `\`). Returns
/// "unknown" for empty/separator-only input. NOTE: a bare drive root like `D:\`
/// yields `D:` here — callers MUST additionally reject it via `is_repo_rootish`
/// (a repo is never a drive or filesystem root).
fn repo_from_path(p: &str) -> String {
    p.trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or("unknown")
        .to_string()
}

/// True when `name` is not a real project name: empty, a relative marker, a
/// drive/filesystem root, a bare drive letter, or still path-like (a separator
/// survived). Such values must never be emitted as a repo — they collapse
/// unrelated work (e.g. everything under `D:\`) into one meaningless bucket.
fn is_repo_rootish(name: &str) -> bool {
    let n = name.trim();
    if n.is_empty() || n == "." || n == ".." || n == "~" {
        return true;
    }
    // A clean basename has no separators; if one survived, a path leaked.
    if n.contains('/') || n.contains('\\') {
        return true;
    }
    // Bare drive letter: "C:" / "D:" (a trailing slash is already trimmed off).
    let b = n.as_bytes();
    if n.len() == 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
        return true;
    }
    false
}

fn has_separator(s: &str) -> bool {
    s.contains(['/', '\\'])
}

/// An id or name that is not a path, in either spelling.
fn is_plain_id(s: &str) -> bool {
    !has_separator(s) && !hides_username(s)
}

/// The user's home directory, or `Users/<name>` / `home/<name>` at a filesystem
/// root: the last segment is a username, which never leaves the machine. A folder
/// called `home` deeper down (`/srv/code/home/app`) is an ordinary parent.
fn is_home(path: &str) -> bool {
    if home_dirs().iter().any(|h| same_path(h, path)) {
        return true;
    }
    let segments: Vec<&str> = path.split(['/', '\\']).filter(|s| !s.is_empty()).collect();
    let [root @ .., parent, _name] = segments.as_slice() else {
        return false;
    };
    // "C:", "file:", the "c" of "/mnt/c" and "/c", and the known mount points.
    let is_root = |s: &&str| {
        s.ends_with(':')
            || s.len() == 1
            || ["mnt", "cygdrive", "var", "usr", "export", "System", "Volumes", "Data"].contains(s)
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

/// PRIVACY: what every name field passes before it is sent. A plain name stays as
/// it is, a path becomes its last segment, and a root, drive or home directory
/// becomes "unknown".
fn name_only(raw: &str) -> String {
    let raw = raw.trim();
    let name = repo_from_path(raw);
    if is_home(raw) || is_repo_rootish(&name) || hides_username(&name) {
        "unknown".to_string()
    } else {
        name
    }
}

/// `name_only` on every key; entries that end up under one name are merged.
fn name_keys<V: Copy>(map: &HashMap<String, V>, add: impl Fn(&mut V, V)) -> HashMap<String, V> {
    let mut out: HashMap<String, V> = HashMap::new();
    for (k, v) in map {
        out.entry(name_only(k)).and_modify(|o| add(o, *v)).or_insert(*v);
    }
    out
}

/// Directory containing `p` (separator-agnostic). None if `p` has no parent.
fn parent_dir(p: &str) -> Option<String> {
    let trimmed = p.trim_end_matches(['/', '\\']);
    let idx = trimmed.rfind(['/', '\\'])?;
    let dir = &trimmed[..idx];
    (!dir.is_empty()).then(|| dir.to_string())
}

/// Every home directory of the user, to reject sessions launched from `~` as a "repo".
/// HOME and USERPROFILE can differ on Windows, and each one's name is a username.
fn home_dirs() -> Vec<String> {
    ["HOME", "USERPROFILE"]
        .iter()
        .filter_map(|k| std::env::var(k).ok())
        .chain(dirs::home_dir().map(|h| h.to_string_lossy().into_owned()))
        .filter(|h| !h.is_empty())
        .collect()
}

/// Windows paths ignore case.
fn same_path(a: &str, b: &str) -> bool {
    let (a, b) = (norm_path(a), norm_path(b));
    a == b || (cfg!(windows) && a.eq_ignore_ascii_case(&b))
}

/// Normalize a path for equality checks: unify separators, drop a trailing one.
fn norm_path(p: &str) -> String {
    p.replace('\\', "/").trim_end_matches('/').to_string()
}

/// Among the directories of touched files, group by git repo and return the
/// dominant one (most touches; ties broken by repo name, ascending). None if no
/// directory resolves to a git repo. Git is queried once per unique directory.
fn dominant_touched_repo(touched_dir_counts: &HashMap<String, i64>) -> Option<String> {
    let mut dirs: Vec<(&String, &i64)> = touched_dir_counts.iter().collect();
    dirs.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
    let mut by_repo: HashMap<String, i64> = HashMap::new();
    let mut cache: HashMap<&str, Option<String>> = HashMap::new();
    for (dir, n) in dirs {
        let repo = cache
            .entry(dir.as_str())
            .or_insert_with(|| git_repo_name(dir))
            .clone();
        if let Some(r) = repo {
            *by_repo.entry(r).or_insert(0) += *n;
        }
    }
    by_repo
        .into_iter()
        .max_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.cmp(&a.0)))
        .map(|(r, _)| r)
}

/// Resolve the repo a session belongs to. A repo is a real git project — never
/// the directory a session was *launched* from when that's a non-repo parent
/// (home, a drive root, a folder holding several repos). Order:
///   1. the hook cwd, if it's a git repo;
///   2. the most-frequent transcript cwd that is a git repo;
///   3. the dominant git repo among the files the session actually touched, so a
///      session run from `D:\` that edits `D:\tokenmoth\…` resolves to `tokenmoth`
///      (#217);
///   4. the basename of the best cwd — but a root/drive/home or anything
///      path-like yields "unknown" rather than a bogus bucket.
/// PRIVACY: only a repo *basename* is ever returned; paths are inspected locally
/// and never sent.
fn resolve_repo(
    hook_cwd: Option<&str>,
    cwd_counts: &HashMap<String, i64>,
    touched_dir_counts: &HashMap<String, i64>,
) -> String {
    // 1) the cwd the session ended in, if it's a git repo — most accurate.
    if let Some(c) = hook_cwd {
        if let Some(r) = git_repo_name(c) {
            return r;
        }
    }
    // 2) the dominant transcript cwd that is a git repo (ties broken by path).
    let mut cwds: Vec<(&String, &i64)> = cwd_counts.iter().collect();
    cwds.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
    for (cwd, _) in &cwds {
        if let Some(r) = git_repo_name(cwd) {
            return r;
        }
    }
    // 3) the git repo most touched files live in — catches sessions launched from
    //    a non-repo parent that nonetheless worked on a real project (#217).
    if let Some(r) = dominant_touched_repo(touched_dir_counts) {
        return r;
    }
    // 4) fallback: basename of the dominant transcript cwd (where work happened),
    //    else the hook cwd. Reject home/roots/drives/path-like → "unknown" so we
    //    never bucket unrelated work under a folder that isn't a project.
    let best = cwds
        .first()
        .map(|(c, _)| (*c).clone())
        .or_else(|| hook_cwd.map(str::to_string))
        .unwrap_or_else(|| ".".to_string());
    name_only(&best)
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---- `tokenmoth group` (#228) ----

    fn parse(args: &[&str]) -> Result<Cli, clap::Error> {
        Cli::try_parse_from(std::iter::once("tokenmoth").chain(args.iter().copied()))
    }

    // ---- stale binaries on PATH (#263) ----

    #[cfg(unix)]
    fn fake_binary(dir: &Path, version: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(dir).unwrap();
        let bin = dir.join("tokenmoth");
        std::fs::write(&bin, format!("#!/bin/sh\necho 'tokenmoth {version}'\n")).unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        bin
    }

    #[cfg(unix)]
    #[test]
    fn setup_warns_when_an_older_binary_shadows_this_one_and_names_the_fix() {
        let base = std::env::temp_dir().join(format!("tm_shadow_{}", std::process::id()));
        let old = fake_binary(&base.join("home/.cargo/bin"), "0.1.1");
        let me = fake_binary(&base.join("home/.local/bin"), "0.1.7");
        let path = std::env::join_paths([old.parent().unwrap(), me.parent().unwrap()]).unwrap();
        let out = path_report(&me, &path, "0.1.7").join("\n");
        let _ = std::fs::remove_dir_all(&base);
        assert!(out.contains(&format!("→ {}  0.1.1", old.display())), "{out}");
        assert!(out.contains(&format!("{}  0.1.7 (this one)", me.display())), "{out}");
        assert!(out.contains("⚠"), "{out}");
        assert!(out.contains("cargo uninstall tokenmoth-cli"), "{out}");
    }

    #[cfg(unix)]
    #[test]
    fn setup_is_quiet_when_this_binary_wins_on_path() {
        let base = std::env::temp_dir().join(format!("tm_wins_{}", std::process::id()));
        let me = fake_binary(&base.join("a"), "0.1.7");
        let older = fake_binary(&base.join("home/.cargo/bin"), "0.1.1");
        let path = std::env::join_paths([me.parent().unwrap(), older.parent().unwrap()]).unwrap();
        let out = path_report(&me, &path, "0.1.7").join("\n");
        let _ = std::fs::remove_dir_all(&base);
        assert!(out.contains(&format!("→ {}  0.1.7 (this one)", me.display())), "{out}");
        assert!(!out.contains("shadows"), "{out}");
    }

    #[test]
    fn removal_hint_names_the_right_uninstall_per_install_kind() {
        assert_eq!(removal_hint(Path::new("/home/u/.cargo/bin/tokenmoth")), "cargo uninstall tokenmoth-cli");
        assert_eq!(
            removal_hint(Path::new("/home/u/.npm/_npx/0a1b2c/node_modules/tokenmoth/bin/cli.js")),
            remove_command(Path::new("/home/u/.npm/_npx/0a1b2c"), true, cfg!(windows))
        );
        assert_eq!(
            removal_hint(Path::new("/usr/local/lib/node_modules/tokenmoth/bin/cli.js")),
            "npm uninstall -g tokenmoth"
        );
        let bin = Path::new("/home/u/.local/bin/tokenmoth");
        assert_eq!(removal_hint(bin), remove_command(bin, false, cfg!(windows)));
    }

    #[cfg(unix)]
    #[test]
    fn removal_hint_quotes_paths_with_spaces() {
        assert_eq!(
            removal_hint(Path::new("/Volumes/My SSD/.npm/_npx/0a1b/node_modules/tokenmoth")),
            "rm -rf '/Volumes/My SSD/.npm/_npx/0a1b'"
        );
        assert_eq!(removal_hint(Path::new("/Users/a b/bin/tokenmoth")), "rm '/Users/a b/bin/tokenmoth'");
    }

    #[test]
    fn remove_command_uses_powershell_quoting_on_windows() {
        let p = Path::new(r"C:\Users\o'b\AppData\Local\npm-cache\_npx\0a1b");
        assert_eq!(
            remove_command(p, true, true),
            r"Remove-Item -Recurse -Force 'C:\Users\o''b\AppData\Local\npm-cache\_npx\0a1b'"
        );
        assert_eq!(remove_command(Path::new("/x/it's"), false, false), r"rm '/x/it'\''s'");
    }

    #[cfg(unix)]
    #[test]
    fn setup_warns_when_the_winning_binary_has_no_readable_version() {
        use std::os::unix::fs::PermissionsExt;
        let base = std::env::temp_dir().join(format!("tm_unknown_{}", std::process::id()));
        let odd = base.join("odd");
        std::fs::create_dir_all(&odd).unwrap();
        std::fs::write(odd.join("tokenmoth"), "#!/bin/sh\nexit 1\n").unwrap();
        std::fs::set_permissions(odd.join("tokenmoth"), std::fs::Permissions::from_mode(0o755)).unwrap();
        let newer = fake_binary(&base.join("newer"), "0.9.0");
        let me = fake_binary(&base.join("me"), "0.1.7");
        let p1 = std::env::join_paths([&odd, &me.parent().unwrap().to_path_buf()]).unwrap();
        let out = path_report(&me, &p1, "0.1.7").join("\n");
        let p2 = std::env::join_paths([newer.parent().unwrap(), me.parent().unwrap()]).unwrap();
        let quiet = path_report(&me, &p2, "0.1.7").join("\n");
        let _ = std::fs::remove_dir_all(&base);
        assert!(out.contains("version unknown") && out.contains("⚠"), "{out}");
        assert!(!quiet.contains("⚠"), "a newer winner is not stale: {quiet}");
    }

    #[test]
    fn stale_npx_copies_lists_only_older_versions() {
        let base = std::env::temp_dir().join(format!("tm_npx_{}", std::process::id()));
        for (hash, v) in [("aaa", "0.1.1"), ("bbb", "0.1.7"), ("ccc", "0.2.0")] {
            let pkg = base.join("_npx").join(hash).join("node_modules/tokenmoth");
            std::fs::create_dir_all(&pkg).unwrap();
            std::fs::write(pkg.join("package.json"), format!(r#"{{"name":"tokenmoth","version":"{v}"}}"#)).unwrap();
        }
        std::fs::create_dir_all(base.join("_npx/ddd/node_modules")).unwrap(); // other package
        let stale = stale_npx_copies(&base, "0.1.7");
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(stale, vec![(base.join("_npx/aaa"), "0.1.1".to_string())]);
    }

    #[test]
    fn version_older_compares_numerically() {
        assert!(version_older("0.1.9", "0.1.10"));
        assert!(version_older("0.1.1", "0.2.0"));
        assert!(!version_older("0.1.7", "0.1.7"));
        assert!(!version_older("1.0.0", "0.9.9"));
        assert!(!version_older("garbage", "0.1.7"));
    }

    #[test]
    fn setup_and_backfill_need_no_key_in_argv() {
        match parse(&["setup", "--api-url", "u"]).unwrap().cmd {
            Cmd::Setup { key, .. } => assert_eq!(key, None),
            _ => panic!("expected setup"),
        }
        match parse(&["backfill"]).unwrap().cmd {
            Cmd::Backfill { key, .. } => assert_eq!(key, None),
            _ => panic!("expected backfill"),
        }
    }

    #[test]
    fn setup_key_comes_from_flag_env_prompt_then_saved_file() {
        assert_eq!(pick_setup_key(Some("tm_flag"), Some("tm_env"), "tm_typed", None).as_deref(), Some("tm_flag"));
        assert_eq!(pick_setup_key(None, Some("tm_env"), "tm_typed", None).as_deref(), Some("tm_env"));
        assert_eq!(pick_setup_key(None, None, " tm_typed \n", Some("tm_saved\n")).as_deref(), Some("tm_typed"));
        assert_eq!(pick_setup_key(None, None, "\n", Some("tm_saved\n")).as_deref(), Some("tm_saved"));
        assert_eq!(pick_setup_key(None, None, "", None), None);
    }

    #[test]
    fn cli_definition_is_valid() {
        use clap::CommandFactory;
        Cli::command().debug_assert();
    }

    #[test]
    fn group_add_parses_repos_group_and_api_url() {
        let cli = parse(&[
            "group", "add", "token-moth", "tokenmoth", "--as", "tokenmoth",
            "--api-url", "http://localhost:8080",
        ])
        .unwrap();
        match cli.cmd {
            Cmd::Group { action: GroupCmd::Add { repos, group, key, api_url } } => {
                assert_eq!(repos, ["token-moth", "tokenmoth"]);
                assert_eq!(group, "tokenmoth");
                assert_eq!(key, None);
                assert_eq!(api_url, "http://localhost:8080");
            }
            _ => panic!("expected group add"),
        }
    }

    #[test]
    fn group_add_requires_repos_and_as() {
        assert!(parse(&["group", "add", "--as", "g"]).is_err());
        assert!(parse(&["group", "add", "a", "b"]).is_err());
    }

    #[test]
    fn group_list_and_rm_parse_with_defaults() {
        match parse(&["group", "list"]).unwrap().cmd {
            Cmd::Group { action: GroupCmd::List { key, api_url } } => {
                assert_eq!(key, None);
                assert_eq!(api_url, DEFAULT_API);
            }
            _ => panic!("expected group list"),
        }
        match parse(&["group", "rm", "moth", "--member", "TokenMoth", "--key", "tm_x"]).unwrap().cmd {
            Cmd::Group { action: GroupCmd::Rm { group, member, key, .. } } => {
                assert_eq!(group, "moth");
                assert_eq!(member.as_deref(), Some("TokenMoth"));
                assert_eq!(key.as_deref(), Some("tm_x"));
            }
            _ => panic!("expected group rm"),
        }
        assert!(parse(&["group", "rm"]).is_err());
    }

    #[test]
    fn group_auto_is_read_only_by_default_and_yes_needs_apply() {
        let flags = |args: &[&str]| match parse(args).unwrap().cmd {
            Cmd::Group { action: GroupCmd::Auto { apply, yes, .. } } => (apply, yes),
            _ => panic!("expected group auto"),
        };
        assert_eq!(flags(&["group", "auto"]), (false, false));
        assert_eq!(flags(&["group", "auto", "--apply"]), (true, false));
        assert_eq!(flags(&["group", "auto", "--apply", "--yes"]), (true, true));
        assert!(parse(&["group", "auto", "--yes"]).is_err());
    }

    /// Serve one canned reply (status, body) per request; returns the base URL and the request
    /// lines seen.
    fn stub_api(replies: Vec<(&'static str, &'static str)>) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let seen = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for (status, body) in replies {
                let (stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream);
                let mut first = String::new();
                reader.read_line(&mut first).unwrap();
                let mut len = 0;
                loop {
                    let mut h = String::new();
                    reader.read_line(&mut h).unwrap();
                    if let Some(v) = h.to_ascii_lowercase().strip_prefix("content-length:") {
                        len = v.trim().parse().unwrap();
                    }
                    if h.trim().is_empty() {
                        break;
                    }
                }
                let mut sent = vec![0; len];
                reader.read_exact(&mut sent).unwrap();
                seen.push(format!("{} {}", first.trim(), String::from_utf8(sent).unwrap()));
                write!(
                    reader.get_mut(),
                    "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
            seen
        });
        (url, seen)
    }

    const SUGGESTION: &str =
        r#"[{"proposed_group":"moth","members":["moth","Moth"],"reason":"same name"}]"#;

    fn run_auto(api_url: String, apply: bool) -> anyhow::Result<()> {
        cmd_group(&GroupCmd::Auto { apply, yes: apply, key: Some("tm_x".into()), api_url })
    }

    #[test]
    fn group_auto_without_apply_only_reads() {
        // One reply only: a merge request would find no server and fail.
        let (url, seen) = stub_api(vec![("200 OK", SUGGESTION)]);
        run_auto(url, false).unwrap();
        let seen = seen.join().unwrap();
        assert_eq!(seen.len(), 1);
        assert!(seen[0].starts_with("GET /v1/repo-groups/suggestions "), "{seen:?}");
    }

    #[test]
    fn group_auto_apply_yes_merges_each_suggestion() {
        let (url, seen) = stub_api(vec![("200 OK", SUGGESTION), ("200 OK", "")]);
        run_auto(url, true).unwrap();
        let seen = seen.join().unwrap();
        assert!(seen[1].starts_with("POST /v1/repo-groups "), "{seen:?}");
        assert!(seen[1].contains(r#""group":"moth""#), "{seen:?}");
        assert!(seen[1].contains(r#""repos":["moth","Moth"]"#), "{seen:?}");
    }

    /// `group auto --apply` with the given text typed at the prompts.
    fn run_auto_typing(api_url: &str, typed: &str) -> anyhow::Result<()> {
        let client = reqwest::blocking::Client::new();
        let mut input = typed.as_bytes();
        group_auto(&client, api_url, "tm_x", true, || read_yes(&mut input))
    }

    #[test]
    fn group_auto_apply_merges_nothing_without_a_yes() {
        for typed in ["n\n", "\n", "", "maybe\n"] {
            // One reply only: a merge request would fail the command.
            let (url, seen) = stub_api(vec![("200 OK", SUGGESTION)]);
            run_auto_typing(&url, typed).unwrap();
            assert_eq!(seen.join().unwrap().len(), 1, "typed {typed:?}");
        }
    }

    #[test]
    fn group_auto_apply_asks_per_suggestion_and_goes_on_after_a_failure() {
        let three = r#"[{"proposed_group":"a","members":["a","A"],"reason":"r"},
            {"proposed_group":"b","members":["b","B"],"reason":"r"},
            {"proposed_group":"c","members":["c","C"],"reason":"r"}]"#;
        let (url, seen) = stub_api(vec![("200 OK", three), ("409 Conflict", "taken"), ("200 OK", "")]);
        let err = run_auto_typing(&url, "y\nn\nyes\n").unwrap_err();
        assert_eq!(err.to_string(), "1 merge(s) failed");
        let seen = seen.join().unwrap();
        assert!(seen[1].contains(r#""group":"a""#), "{seen:?}");
        assert!(seen[2].contains(r#""group":"c""#), "{seen:?}");
    }

    #[test]
    fn suggestion_line_names_the_group_once() {
        let s: Vec<GroupSuggestion> = serde_json::from_str(SUGGESTION).unwrap();
        assert_eq!(suggestion_line(&s[0]), "moth  ←  Moth  (same name)");
    }

    #[test]
    fn group_help_documents_each_subcommand() {
        use clap::CommandFactory;
        let mut cmd = Cli::command();
        let group = cmd.find_subcommand_mut("group").unwrap();
        for sub in ["list", "add", "auto", "rm"] {
            let sc = group.find_subcommand(sub).unwrap_or_else(|| panic!("missing {sub}"));
            assert!(sc.get_about().is_some(), "`group {sub}` has no help text");
            for arg in sc.get_arguments().filter(|a| a.get_id() != "help") {
                assert!(arg.get_help().is_some(), "`group {sub}` arg {} undocumented", arg.get_id());
            }
        }
    }

    #[test]
    fn encode_segment_escapes_reserved_chars() {
        assert_eq!(encode_segment("token-moth_1.x~"), "token-moth_1.x~");
        assert_eq!(encode_segment("my group/x"), "my%20group%2Fx");
        assert_eq!(encode_segment("café"), "caf%C3%A9");
    }

    #[test]
    fn backoff_grows_then_caps() {
        assert_eq!(backoff(0), Duration::from_secs(1));
        assert_eq!(backoff(1), Duration::from_secs(2));
        assert_eq!(backoff(2), Duration::from_secs(4));
        assert_eq!(backoff(3), Duration::from_secs(8));
        // capped at 30s no matter how high the attempt count climbs
        assert_eq!(backoff(10), Duration::from_secs(30));
    }

    #[test]
    fn iso_since_prefix_compare() {
        // The --since filter relies on lexical ordering of ISO-8601 timestamps.
        assert!("2026-03-04T12:00:00Z" >= "2026-01-01");
        assert!("2025-12-31T23:59:59Z" < "2026-01-01");
    }

    #[test]
    fn mcp_advertises_report_session_tool() {
        let tools = mcp_tools_result();
        let arr = tools["tools"].as_array().unwrap();
        assert_eq!(arr.len(), 1);
        assert_eq!(arr[0]["name"], "report_session");
        assert_eq!(arr[0]["inputSchema"]["required"][0], "session_id");
    }

    #[test]
    fn mcp_desktop_body_is_tagged_and_defaults() {
        let args = json!({ "session_id": "d1", "input_tokens": 42, "model": "claude-opus-4-8" });
        let body = desktop_telemetry_body("d1", &args);
        assert_eq!(body["source"], "desktop_mcp");
        assert_eq!(body["cli_version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(body["input_tokens"], 42);
        assert_eq!(body["output_tokens"], 0); // missing → 0, never null
        assert_eq!(body["project_path"], "Claude Desktop");
        assert_eq!(body["model"], "claude-opus-4-8");
    }

    #[test]
    fn rpc_error_keeps_id_and_code() {
        let e = rpc_err(Some(json!(7)), -32601, "method not found");
        assert_eq!(e["id"], 7);
        assert_eq!(e["error"]["code"], -32601);
        assert_eq!(e["jsonrpc"], "2.0");
    }

    #[test]
    fn aggregates_usage_and_takes_last_model() {
        let t = concat!(
            r#"{"type":"user","message":{"role":"user","content":"hi"}}"#,
            "\n",
            r#"{"type":"assistant","message":{"model":"claude-sonnet-4-6","usage":{"input_tokens":100,"output_tokens":200,"cache_read_input_tokens":10,"cache_creation_input_tokens":1}}}"#,
            "\n",
            r#"{"type":"assistant","message":{"model":"claude-opus-4-8","usage":{"input_tokens":50,"output_tokens":80,"cache_read_input_tokens":5,"cache_creation_input_tokens":2}}}"#,
            "\n",
            // hook-injected context (8 chars → 2 tokens) — counts as overhead, not usage
            r#"{"type":"attachment","attachment":{"type":"hook_success","hookEvent":"SessionStart","hookName":"caveman","content":"abcdefgh"}}"#,
            "\n",
            // attachment without a hookEvent must be ignored
            r#"{"type":"attachment","attachment":{"type":"file","content":"ignored padding here"}}"#,
        );
        let p = parse_transcript(t, &PluginResolver::default());
        assert_eq!((p.input, p.output, p.cread, p.ccreate), (150, 280, 15, 3));
        assert_eq!(p.overhead, 2);
        assert_eq!(p.breakdown.get("caveman"), Some(&2));
        assert_eq!(p.model.as_deref(), Some("claude-opus-4-8"));
        // per-turn series in transcript order: [input, cache_read, cache_creation, output]
        assert_eq!(p.turns, vec![[100, 10, 1, 200], [50, 5, 2, 80]]);
        // every model the session used is attributed separately — not just the
        // last one — so a sonnet/fable detour inside an opus session is visible.
        assert_eq!(p.model_usage.get("claude-sonnet-4-6"), Some(&[100, 10, 1, 200]));
        assert_eq!(p.model_usage.get("claude-opus-4-8"), Some(&[50, 5, 2, 80]));
    }

    #[test]
    fn counts_mcp_tool_calls_by_server_only() {
        let t = concat!(
            r#"{"message":{"role":"assistant","content":[{"type":"tool_use","name":"mcp__vercel__list_projects","input":{"secret":"never-sent"}},{"type":"tool_use","name":"mcp__vercel__get_project"},{"type":"text","text":"hi"}]}}"#,
            "\n",
            r#"{"message":{"role":"assistant","content":[{"type":"tool_use","name":"mcp__figma__get_screenshot"},{"type":"tool_use","name":"Bash"}]}}"#,
        );
        let p = parse_transcript(t, &PluginResolver::default());
        assert_eq!(p.mcp_calls.get("vercel"), Some(&2));
        assert_eq!(p.mcp_calls.get("figma"), Some(&1));
        // built-in tools (no mcp__ prefix) are never counted
        assert_eq!(p.mcp_calls.len(), 2);
    }

    #[test]
    fn downsample_keeps_short_series_and_averages_long_ones() {
        let short = vec![[1, 2, 3, 4]; 10];
        assert_eq!(downsample_turns(&short), short);

        let long: Vec<[i64; 4]> = (0..720).map(|i| [i, 0, 0, 0]).collect();
        let ds = downsample_turns(&long);
        assert!(ds.len() <= MAX_TURN_POINTS);
        // chunk of [0,1] averages to 0 (integer), [2,3] → 2, …
        assert_eq!(ds[0], [0, 0, 0, 0]);
        assert_eq!(ds[1], [2, 0, 0, 0]);
    }

    #[test]
    fn parse_transcript_ignores_garbage_lines() {
        let p = parse_transcript("not json\n{}\n", &PluginResolver::default());
        assert_eq!((p.input, p.output, p.cread, p.ccreate, p.overhead), (0, 0, 0, 0, 0));
        assert!(p.breakdown.is_empty());
        assert_eq!(p.model, None);
    }

    #[test]
    fn install_is_idempotent_and_preserves_other_hooks() {
        let mut root = json!({
            "model": "opus",
            "hooks": {
                "PreToolUse": [
                    { "matcher": "Bash", "hooks": [ { "type": "command", "command": "echo keep" } ] }
                ]
            }
        });
        let cmd = "tokenmoth report --key k --api-url u --detach";
        assert_eq!(install_hook(&mut root, cmd).unwrap(), false); // installed
        assert_eq!(install_hook(&mut root, cmd).unwrap(), true); // idempotent no-op
        assert!(root["hooks"]["PreToolUse"].is_array()); // preserved
        assert_eq!(root["hooks"]["Stop"].as_array().unwrap().len(), 1);
        assert_eq!(root["hooks"]["SessionEnd"].as_array().unwrap().len(), 1);
        assert_eq!(root["model"], "opus");
    }

    #[test]
    fn uninstall_removes_only_tokenmoth_and_tidies() {
        let group = json!({ "hooks": [ { "type": "command", "command": "tokenmoth report --key k --detach" } ] });
        let mut root = json!({
            "hooks": {
                "PreToolUse": [
                    { "matcher": "Bash", "hooks": [ { "type": "command", "command": "echo keep" } ] }
                ],
                "Stop": [ group.clone() ],
                "SessionEnd": [ group.clone() ]
            }
        });
        assert_eq!(uninstall_hook(&mut root), 2); // one per event
        assert!(root["hooks"]["PreToolUse"].is_array()); // kept
        assert!(root["hooks"].get("Stop").is_none()); // emptied + tidied
        assert!(root["hooks"].get("SessionEnd").is_none()); // emptied + tidied
    }

    #[test]
    fn uninstall_on_clean_settings_is_noop() {
        let mut root = json!({ "model": "opus" });
        assert_eq!(uninstall_hook(&mut root), 0);
        assert_eq!(root["model"], "opus");
    }

    #[test]
    fn repo_basename_trims_trailing_slash() {
        assert_eq!(repo_from_path("/a/b/myrepo/"), "myrepo");
        assert_eq!(repo_from_path("/a/b/myrepo"), "myrepo");
    }

    #[test]
    fn hook_content_len_uses_full_file_when_truncated() {
        // no marker → in-line length
        assert_eq!(hook_content_len("abcdefgh"), 8);

        // marker present → full file size (not the preview length)
        let path = std::env::temp_dir().join("tm_hook_full_output_test.txt");
        std::fs::write(&path, vec![b'x'; 40_000]).unwrap();
        let content = format!(
            "Output too large (40KB). Full output saved to: {}\nPreview (first 2KB):\nxxxx",
            path.display()
        );
        assert_eq!(hook_content_len(&content), 40_000);
        let _ = std::fs::remove_file(&path);

        // marker but missing file → falls back to in-line length
        let missing = "Full output saved to: /no/such/file_tm_test.txt\npreview";
        assert_eq!(hook_content_len(missing), missing.len());
    }

    #[test]
    fn hook_label_attributes_to_script_then_falls_back() {
        // script in command → basename stem (no path leaked)
        assert_eq!(
            hook_label("SessionStart", Some("SessionStart:startup"),
                "node \"${CLAUDE_PLUGIN_ROOT}/hooks/inject-claude-md.mjs\""),
            "inject-claude-md"
        );
        assert_eq!(
            hook_label("PreToolUse", Some("PreToolUse:Bash"),
                "node \"${CLAUDE_PLUGIN_ROOT}/hooks/pretooluse-skill-inject.mjs\""),
            "pretooluse-skill-inject"
        );
        // no script → hook name fallback (e.g. caveman's free-text command)
        assert_eq!(
            hook_label("SessionStart", Some("SessionStart:startup"), "Loading caveman mode..."),
            "SessionStart:startup"
        );
        // empty command + no hook name → event
        assert_eq!(hook_label("PreToolUse", None, ""), "PreToolUse");
    }

    #[test]
    fn plugin_resolver_maps_command_and_status_message() {
        // Mimics a plugin config: a script hook + a free-text hook with a
        // statusMessage (Claude Code records the statusMessage, not the command).
        let cfg = json!({
            "hooks": {
                "SessionStart": [{
                    "hooks": [
                        { "type": "command", "command": "node \"${CLAUDE_PLUGIN_ROOT}/hooks/inject-claude-md.mjs\"" },
                        { "type": "command", "command": "node ${CLAUDE_PLUGIN_ROOT}/hooks/activate.js",
                          "statusMessage": "Loading caveman mode..." }
                    ]
                }]
            }
        });
        let mut r = PluginResolver::default();
        r.index("caveman", &cfg);

        // exact command match
        assert_eq!(r.resolve("node \"${CLAUDE_PLUGIN_ROOT}/hooks/inject-claude-md.mjs\""), Some("caveman"));
        // statusMessage (free-text) is what the transcript carries for that hook
        assert_eq!(r.resolve("Loading caveman mode..."), Some("caveman"));
        // script-stem fallback when the command differs but the script matches
        assert_eq!(r.resolve("/abs/path/hooks/inject-claude-md.mjs --flag"), Some("caveman"));
        // unknown → None (caller falls back to hook_label)
        assert_eq!(r.resolve("PreToolUse:Bash"), None);
    }

    #[test]
    fn telemetry_body_only_whitelisted_fields_no_absolute_path() {
        let p = Parsed {
            input: 1,
            output: 2,
            cread: 3,
            ccreate: 4,
            overhead: 5,
            breakdown: HashMap::from([("SessionStart:startup".to_string(), 5)]),
            turns: vec![[1, 3, 4, 2]],
            mcp_calls: HashMap::from([("vercel".to_string(), 3)]),
            model_usage: HashMap::from([("claude-opus-4-8".to_string(), [1, 3, 4, 2])]),
            buckets: BTreeMap::from([(
                BucketKey {
                    model: "claude-opus-4-8".to_string(),
                    subagent: true,
                    fast: false,
                    over_100k: false,
                },
                BucketTokens { input: 1, cache_read: 3, cache_write_5m: 1, cache_write_1h: 3, output: 2 },
            )]),
            model: Some("claude-opus-4-8".to_string()),
            ..Default::default()
        };
        // Live report (ended_at = None) → server stamps now(); no extra key leaks.
        let body = telemetry_body("sess", "tokenmoth", &p, None, &["vercel".to_string()]);
        let obj = body.as_object().unwrap();

        // Exact field whitelist — nothing that could carry transcript / hook text.
        let mut keys: Vec<&str> = obj.keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "baseline_tokens",
                "cache_creation_input_tokens",
                "cache_read_input_tokens",
                "cli_version",
                "counting_version",
                "hook_overhead_breakdown",
                "hook_overhead_tokens",
                "input_tokens",
                "mcp_calls",
                "mcp_servers",
                "model",
                "model_usage",
                "output_tokens",
                "project_path",
                "repo",
                "session_id",
                "turn_count",
                "turn_usage",
                "usage_buckets",
            ]
        );
        // usage_buckets carries only a model id, three flags and counts.
        assert_eq!(
            obj["usage_buckets"],
            json!([{
                "model": "claude-opus-4-8", "subagent": true, "fast": false, "over_100k": false,
                "input": 1, "cache_read": 3, "cache_write_5m": 1, "cache_write_1h": 3, "output": 2,
            }])
        );
        // project_path must be the basename, never an absolute path.
        assert_eq!(obj["project_path"], json!("tokenmoth"));
        assert!(!obj["project_path"].as_str().unwrap().contains('/'));
        // mcp_servers carries only names — no path separators.
        assert_eq!(obj["mcp_servers"], json!(["vercel"]));
        // mcp_calls carries only {server: count} — numbers, no tool names/inputs.
        assert_eq!(obj["mcp_calls"], json!({"vercel": 3}));
        // model_usage carries only {model: [counts]} — numbers + model ids, no content.
        assert_eq!(obj["model_usage"], json!({"claude-opus-4-8": [1, 3, 4, 2]}));
        // baseline = first turn's input + cache_read + cache_creation.
        assert_eq!(obj["baseline_tokens"], json!(8));
        assert_eq!(obj["turn_count"], json!(1));
        // turn_usage is pure numbers: [[input, cache_read, cache_creation, output]].
        assert_eq!(obj["turn_usage"], json!([[1, 3, 4, 2]]));
        // cli_version is the plain x.y.z the API stores; any other shape it drops.
        let version = obj["cli_version"].as_str().unwrap();
        assert_eq!(version, env!("CARGO_PKG_VERSION"));
        assert!(version.split('.').count() == 3 && parse_version(version).is_some());
    }

    /// Paths a sender could be handed. None of them exists as a git repo, and
    /// "moth" stands for the username.
    pub(crate) const PATHS: [(&str, &str); 17] = [
        ("/Users/moth/secret-client/app", "app"),
        ("/home/moth/secret-client/app/", "app"),
        ("C:\\Users\\moth\\secret-client\\app", "app"),
        ("~/secret-client/app", "app"),
        ("file:///Users/moth/secret-client/app", "app"),
        ("/Users/moth", "unknown"),
        ("C:\\Users\\moth\\", "unknown"),
        ("/Users//moth", "unknown"),
        (" /Users/moth ", "unknown"),
        ("/mnt/c/Users/moth", "unknown"),
        ("\\\\wsl$\\Ubuntu\\home\\moth", "unknown"),
        ("/Volumes/Old Disk/Users/moth", "unknown"),
        ("/x/~moth", "unknown"),
        ("/x/-mnt-c-Users-moth-secret-client-app", "unknown"),
        ("-Users-moth-secret-client-app", "unknown"),
        ("/x/-Users-moth-secret-client-app", "unknown"),
        ("C:\\x\\C--Users-moth-secret-client-app", "unknown"),
    ];

    pub(crate) fn assert_no_path(body: &Value) {
        let text = body.to_string();
        for leak in ["/", "\\", "moth\"", "secret-client"] {
            assert!(!text.contains(leak), "{leak} in {text}");
        }
    }

    #[test]
    fn claude_code_body_sends_no_path_in_any_field() {
        for (path, name) in PATHS {
            let p = Parsed {
                breakdown: HashMap::from([(path.to_string(), 5), (name.to_string(), 2)]),
                mcp_calls: HashMap::from([(path.to_string(), 3)]),
                model_usage: HashMap::from([
                    (path.to_string(), [1, 3, 4, 2]),
                    (name.to_string(), [1, 1, 1, 1]),
                ]),
                model: Some(path.to_string()),
                buckets: [path, name]
                    .map(|model| {
                        let key = BucketKey {
                            model: model.to_string(),
                            subagent: true,
                            fast: false,
                            over_100k: false,
                        };
                        (key, BucketTokens { input: 1, output: 2, ..Default::default() })
                    })
                    .into(),
                ..Default::default()
            };
            let body = telemetry_body("sess", path, &p, None, &[path.to_string()]);
            assert_no_path(&body);
            assert_eq!(body["project_path"], name);
            assert_eq!(body["repo"], name);
            assert_eq!(body["model"], name);
            // Keys that become the same name are added up, not dropped.
            assert_eq!(body["hook_overhead_breakdown"], json!({ name: 7 }));
            assert_eq!(body["model_usage"], json!({ name: [2, 4, 5, 3] }));
            // Two paths with one name are one entry; "unknown" twice is one as well.
            let buckets = body["usage_buckets"].as_array().unwrap();
            assert_eq!(buckets.len(), 1);
            assert_eq!(buckets[0]["model"], name);
            assert_eq!([&buckets[0]["input"], &buckets[0]["output"]], [2, 4]);
        }
    }

    #[test]
    fn desktop_body_only_whitelisted_fields_no_absolute_path() {
        for (path, name) in PATHS {
            let args = json!({ "project_path": path, "model": path, "cwd": path, "input_tokens": 1 });
            let body = desktop_telemetry_body("d1", &args);
            let mut keys: Vec<&str> = body.as_object().unwrap().keys().map(String::as_str).collect();
            keys.sort_unstable();
            assert_eq!(
                keys,
                [
                    "cache_creation_input_tokens",
                    "cache_read_input_tokens",
                    "cli_version",
                    "input_tokens",
                    "model",
                    "output_tokens",
                    "project_path",
                    "repo",
                    "session_id",
                    "source",
                ]
            );
            assert_no_path(&body);
            assert_eq!(body["project_path"], name);
        }
        // A plain name is kept; an empty one counts as not given.
        let project = |p: &str| desktop_telemetry_body("d1", &json!({ "project_path": p }))["project_path"].clone();
        assert_eq!(project("my notes"), "my notes");
        assert_eq!(project(" "), "Claude Desktop");
    }

    #[test]
    fn a_path_is_never_taken_as_session_id() {
        let client = reqwest::blocking::Client::new();
        for (path, _) in PATHS {
            assert_eq!(hook_session_id(&json!({ "session_id": path })), None);
            let line = json!({ "sessionId": path }).to_string();
            let p = parse_transcript(&line, &PluginResolver::default());
            assert_eq!(p.session_id, None);
            // Not by backfill either, from the lines or from the file name (#344).
            let dir = std::env::temp_dir().join(format!("tm_path_id_{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let files = [dir.join("s1.jsonl"), dir.join("-Users-moth-app.jsonl")];
            std::fs::write(&files[0], &line).unwrap();
            std::fs::write(&files[1], json!({ "sessionId": "-Users-moth-app" }).to_string()).unwrap();
            let (sent, skipped) = sessions_to_send(&files, &PluginResolver::default(), None, None, &HashSet::new());
            let _ = std::fs::remove_dir_all(&dir);
            assert_eq!((sent.len(), skipped), (0, 2));
            // Refused before any request: the URL is not reachable.
            let params = json!({ "name": "report_session", "arguments": { "session_id": path } });
            let r = mcp_tools_call(&client, "http://127.0.0.1:1", "k", Some(json!(1)), Some(&params));
            let text = r["result"]["content"][0]["text"].as_str().unwrap();
            assert!(text.contains("session_id must be an id"), "{text}");
        }
    }

    #[test]
    fn only_a_home_directory_at_a_root_is_not_a_repo() {
        // Dotfiles in git: the toplevel's name would be the username.
        for top in ["/Users/moth", "/home/moth", "/var/home/moth", "C:/Users/moth"] {
            assert_eq!(toplevel_name(top), None, "{top}");
        }
        for (top, name) in [
            ("/Users/moth/work/home/dashboard", "dashboard"),
            ("/srv/code/users/api", "api"),
            ("D:/work/home/app", "app"),
            ("/Users/moth/home-assistant", "home-assistant"),
        ] {
            assert_eq!(toplevel_name(top).as_deref(), Some(name));
            assert_eq!(name_only(top), name);
        }
    }

    #[test]
    fn group_commands_refuse_a_path_before_the_request() {
        // The URL is not reachable, so any request would give another error.
        let url = "http://127.0.0.1:1".to_string();
        let path = "/Users/moth/secret-client/app".to_string();
        let key = Some("tm_x".to_string());
        let (u, k) = (url.clone(), key.clone());
        for action in [
            GroupCmd::Add { repos: vec![path.clone()], group: "g".into(), key: k.clone(), api_url: u.clone() },
            GroupCmd::Add { repos: vec!["a".into()], group: path.clone(), key: k.clone(), api_url: u.clone() },
            GroupCmd::Add { repos: vec!["C--Users-moth-app".into()], group: "g".into(), key: k.clone(), api_url: u.clone() },
            GroupCmd::Rm { group: path.clone(), member: None, key: k, api_url: u },
            GroupCmd::Rm { group: "g".into(), member: Some(path), key, api_url: url },
        ] {
            let err = cmd_group(&action).unwrap_err().to_string();
            assert!(err.contains("nothing was sent"), "{err}");
        }
    }

    #[test]
    fn hook_label_never_carries_a_path() {
        let win = "node C:\\Users\\moth\\hooks\\inject.js";
        assert_eq!(hook_label("Stop", None, win), "inject");
        assert_eq!(hook_label("FileChanged", Some("FileChanged:/Users/moth/a"), "x"), "FileChanged");
    }

    #[test]
    fn backfill_body_carries_ended_at() {
        let p = Parsed { input: 1, ..Default::default() };
        let body = telemetry_body("sess", "repo", &p, Some("2026-06-09T12:00:00Z"), &[]);
        assert_eq!(body["ended_at"], json!("2026-06-09T12:00:00Z"));
    }

    #[test]
    fn parse_transcript_captures_session_meta_for_backfill() {
        let t = concat!(
            r#"{"sessionId":"abc-123","cwd":"/Users/x/proj","timestamp":"2026-06-09T10:00:00Z","message":{"usage":{"input_tokens":5}}}"#,
            "\n",
            r#"{"sessionId":"abc-123","cwd":"/Users/x/proj","timestamp":"2026-06-09T10:05:00Z","message":{"usage":{"output_tokens":7}}}"#,
        );
        let p = parse_transcript(t, &PluginResolver::default());
        assert_eq!(p.session_id.as_deref(), Some("abc-123"));
        assert_eq!(p.cwd_counts.get("/Users/x/proj"), Some(&2)); // counted per line
        assert_eq!(p.last_ts.as_deref(), Some("2026-06-09T10:05:00Z")); // last wins
    }

    #[test]
    fn model_ignores_synthetic_pseudo_model() {
        // A real model turn, then a trailing <synthetic> turn — the session must
        // keep the real model, not be relabeled synthetic (#108).
        let t = concat!(
            r#"{"message":{"model":"claude-opus-4-8","usage":{"input_tokens":10}}}"#,
            "\n",
            r#"{"message":{"model":"<synthetic>","usage":{"output_tokens":0}}}"#,
        );
        let p = parse_transcript(t, &PluginResolver::default());
        assert_eq!(p.model.as_deref(), Some("claude-opus-4-8"));
    }

    #[test]
    fn key_resolution_order_flag_env_file() {
        // flag beats env beats file
        assert_eq!(pick_key(Some("k_flag"), Some("k_env"), Some("k_file")), Some("k_flag".into()));
        assert_eq!(pick_key(None, Some("k_env"), Some("k_file")), Some("k_env".into()));
        assert_eq!(pick_key(None, None, Some("k_file\n")), Some("k_file".into()));
        // file: first line only, trimmed (future-proofs extra lines)
        assert_eq!(pick_key(None, None, Some(" tm_abc \nextra")), Some("tm_abc".into()));
        // blank candidates fall through instead of winning
        assert_eq!(pick_key(Some("  "), Some(""), Some("k_file")), Some("k_file".into()));
        // nothing anywhere → None (report becomes a silent no-op)
        assert_eq!(pick_key(None, None, None), None);
        assert_eq!(pick_key(None, None, Some(" \n")), None);
    }

    #[test]
    fn atomic_write_leaves_no_temp_file_and_replaces_content() {
        let dir = std::env::temp_dir().join(format!("tm_atomic_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("settings.json");

        write_settings(&path, &json!({"a": 1})).unwrap();
        // overwrite an existing target (the crash-sensitive case)
        write_settings(&path, &json!({"a": 2})).unwrap();

        let v: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(v["a"], 2);
        // temp file is gone after success — only the target remains
        let names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["settings.json"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(unix)]
    fn credentials_file_is_0600_and_no_temp_left() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("tm_cred_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("credentials");

        write_credentials_file(&path, "tm_secret").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "tm_secret\n");
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        // overwrite keeps the tight mode and leaves no temp file
        write_credentials_file(&path, "tm_other").unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["credentials"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_or_blank_session_id_yields_none() {
        // None → process_report skips the POST instead of sending "unknown".
        assert_eq!(hook_session_id(&json!({})), None);
        assert_eq!(hook_session_id(&json!({"session_id": ""})), None);
        assert_eq!(hook_session_id(&json!({"session_id": "   "})), None);
        assert_eq!(hook_session_id(&json!({"session_id": null})), None);
        assert_eq!(hook_session_id(&json!({"session_id": "abc-123"})), Some("abc-123".into()));
    }

    #[test]
    fn shell_quote_only_when_needed() {
        assert_eq!(shell_quote("/usr/local/bin/tokenmoth"), "/usr/local/bin/tokenmoth");
        assert_eq!(shell_quote("https://api.tokenmoth.com"), "https://api.tokenmoth.com");
        assert_eq!(
            shell_quote("/Applications/My Tools/tokenmoth"),
            "'/Applications/My Tools/tokenmoth'"
        );
        // embedded single quote is escaped the POSIX way
        assert_eq!(shell_quote("a'b"), r"'a'\''b'");
    }

    #[test]
    fn setup_twice_with_different_keys_keeps_second_key_and_one_hook_per_event() {
        let dir = std::env::temp_dir().join(format!("tm_setup_twice_{}", std::process::id()));
        let cred = dir.join("credentials");
        let mut root = json!({ "model": "opus" });

        write_credentials_file(&cred, "tm_first_key_aaaaaaaa").unwrap();
        assert!(apply_setup(&mut root, "/opt/tm/tokenmoth", DEFAULT_API).unwrap().changed);
        write_credentials_file(&cred, "tm_second_key_bbbbbbb").unwrap();
        // Same binary + URL: the settings stay as they are.
        assert!(!apply_setup(&mut root, "/opt/tm/tokenmoth", DEFAULT_API).unwrap().changed);

        assert_eq!(std::fs::read_to_string(&cred).unwrap(), "tm_second_key_bbbbbbb\n");
        for ev in EVENTS {
            let groups = root["hooks"][ev].as_array().unwrap();
            assert_eq!(groups.len(), 1, "{ev}");
            let cmd = groups[0]["hooks"][0]["command"].as_str().unwrap();
            assert_eq!(cmd, "/opt/tm/tokenmoth report --api-url https://api.tokenmoth.com --detach");
        }
        assert_eq!(root["model"], "opus");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn setup_replaces_legacy_inline_key_hook_from_another_binary() {
        let legacy = json!({ "hooks": [ { "type": "command",
            "command": "/home/u/.cargo/bin/tokenmoth report --key tm_old_key_zzzz --api-url u --detach" } ] });
        let mut root = json!({ "hooks": {
            "Stop": [ legacy.clone() ],
            "SessionEnd": [ legacy ],
            "PreToolUse": [ { "hooks": [ { "type": "command", "command": "echo keep" } ] } ]
        } });
        let out = apply_setup(&mut root, "/home/u/.local/bin/tokenmoth", DEFAULT_API).unwrap();
        assert!(out.changed);
        assert!(out.removed_inline_key);
        assert_eq!(out.previous_bins, vec!["/home/u/.cargo/bin/tokenmoth".to_string()]);
        let serialized = root.to_string();
        assert!(!serialized.contains("tm_old_key_zzzz"));
        assert!(!serialized.contains(".cargo/bin"));
        assert!(root["hooks"]["PreToolUse"].is_array());
        assert_eq!(root["hooks"]["Stop"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn hook_binary_handles_plain_and_quoted_paths() {
        assert_eq!(
            hook_binary("/usr/local/bin/tokenmoth report --api-url u --detach").as_deref(),
            Some("/usr/local/bin/tokenmoth")
        );
        assert_eq!(
            hook_binary("'/Applications/My Tools/tokenmoth' report --detach").as_deref(),
            Some("/Applications/My Tools/tokenmoth")
        );
        assert_eq!(hook_binary("echo keep"), None);
        assert_eq!(
            hook_binary("'/Users/x/My report/tokenmoth' report --detach").as_deref(),
            Some("/Users/x/My report/tokenmoth")
        );
    }

    #[test]
    fn key_hint_never_shows_the_whole_key() {
        assert_eq!(key_hint("tm_c674abcdef0123456789"), "tm_c674…");
        assert_eq!(key_hint("tm_short"), "tm…");
        assert_eq!(key_hint(""), "…");
    }

    #[cfg(unix)]
    #[test]
    fn other_binaries_on_path_skips_self_and_duplicates() {
        use std::os::unix::fs::symlink;
        let base = std::env::temp_dir().join(format!("tm_path_scan_{}", std::process::id()));
        let (a, b, c) = (base.join("a"), base.join("b"), base.join("c"));
        for d in [&a, &b, &c] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(a.join("tokenmoth"), "").unwrap(); // the running binary
        std::fs::write(b.join("tokenmoth"), "").unwrap(); // a second install
        symlink(a.join("tokenmoth"), c.join("tokenmoth")).unwrap(); // link to self
        let path = std::env::join_paths([&a, &b, &c, &b]).unwrap();
        assert_eq!(other_binaries_on_path(&a.join("tokenmoth"), &path), vec![b.join("tokenmoth")]);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn setup_twice_on_windows_paths_keeps_one_hook_per_event() {
        let bin = r"C:\Users\u\AppData\Roaming\npm\node_modules\tokenmoth\vendor\tokenmoth.exe";
        let mut root = json!({});
        assert!(apply_setup(&mut root, bin, DEFAULT_API).unwrap().changed);
        let again = apply_setup(&mut root, bin, DEFAULT_API).unwrap();
        assert!(!again.changed);
        assert_eq!(again.previous_bins, vec![bin.to_string()]);
        for ev in EVENTS {
            assert_eq!(root["hooks"][ev].as_array().unwrap().len(), 1, "{ev}");
        }
        assert_eq!(uninstall_hook(&mut root), 2);
    }

    #[test]
    fn hook_binary_never_returns_an_env_prefix_or_key() {
        let cmd = "env TOKENMOTH_API_KEY=tm_secret_value tokenmoth report --detach";
        assert_eq!(hook_binary(cmd).as_deref(), Some("tokenmoth"));
        assert_eq!(hook_binary("TOKENMOTH_API_KEY=tm_secret_value report"), None);
        let mut root = json!({ "hooks": { "Stop": [ { "hooks": [ { "type": "command",
            "command": "/b/tokenmoth report '--key=tm_inline_value' --detach" } ] } ] } });
        let out = apply_setup(&mut root, "/b/tokenmoth", DEFAULT_API).unwrap();
        assert!(out.removed_inline_key);
        assert!(out.previous_bins.iter().all(|b| !b.contains("tm_")));
    }

    #[cfg(unix)]
    #[test]
    fn other_binaries_on_path_ignores_the_npm_launcher() {
        use std::os::unix::fs::symlink;
        let base = std::env::temp_dir().join(format!("tm_npm_layout_{}", std::process::id()));
        let pkg = base.join("node_modules/tokenmoth");
        let dotbin = base.join("node_modules/.bin");
        for d in [pkg.join("vendor"), pkg.join("bin"), dotbin.clone()] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(pkg.join("vendor/tokenmoth"), "").unwrap(); // running binary
        std::fs::write(pkg.join("bin/cli.js"), "").unwrap();
        symlink("../tokenmoth/bin/cli.js", dotbin.join("tokenmoth")).unwrap();
        let path = std::env::join_paths([&dotbin]).unwrap();
        assert!(other_binaries_on_path(&pkg.join("vendor/tokenmoth"), &path).is_empty());
        // Running another binary: the npm install IS a second tokenmoth.
        let cargo = base.join("cargo/bin");
        std::fs::create_dir_all(&cargo).unwrap();
        std::fs::write(cargo.join("tokenmoth"), "").unwrap();
        assert_eq!(other_binaries_on_path(&cargo.join("tokenmoth"), &path), vec![dotbin.join("tokenmoth")]);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn detects_tokenmoth_hook_with_quoted_binary_path() {
        let quoted = json!({ "hooks": [ { "type": "command",
            "command": "'/Applications/My Tools/tokenmoth' report --api-url u --detach" } ] });
        assert!(group_has_tokenmoth(&quoted));
        // legacy unquoted form (with inline key) still detected → uninstall/upgrade works
        let legacy = json!({ "hooks": [ { "type": "command",
            "command": "/usr/local/bin/tokenmoth report --key tm_x --api-url u --detach" } ] });
        assert!(group_has_tokenmoth(&legacy));
        let other = json!({ "hooks": [ { "type": "command", "command": "echo keep" } ] });
        assert!(!group_has_tokenmoth(&other));
    }

    #[test]
    fn resolve_repo_falls_back_to_dominant_cwd_basename() {
        // No path here is a real git repo, so resolution falls through to the
        // basename of the most-frequent transcript cwd (#109 fallback path).
        let no_files = HashMap::new();
        let mut counts = HashMap::new();
        counts.insert("/no/such/myrepo".to_string(), 50);
        counts.insert("/no/such/home".to_string(), 3);
        assert_eq!(resolve_repo(None, &counts, &no_files), "myrepo");
        // A non-repo hook cwd doesn't win over the dominant transcript cwd.
        assert_eq!(resolve_repo(Some("/no/such/home"), &counts, &no_files), "myrepo");
    }

    #[test]
    fn repo_from_path_handles_windows_separators() {
        assert_eq!(repo_from_path("D:\\tokenmoth\\"), "tokenmoth");
        assert_eq!(repo_from_path("C:\\a\\b"), "b");
        assert_eq!(repo_from_path("D:/proj/"), "proj");
        assert_eq!(repo_from_path("/a/b/sippd"), "sippd");
        // A bare drive root reduces to the drive token (rejected by is_repo_rootish).
        assert_eq!(repo_from_path("D:\\"), "D:");
        assert_eq!(repo_from_path(""), "unknown");
    }

    #[test]
    fn is_repo_rootish_flags_roots_drives_and_paths() {
        for r in ["", ".", "..", "~", "/", "\\", "D:", "c:", "a/b", "a\\b", "D:\\"] {
            assert!(is_repo_rootish(r), "{r:?} should be root-ish");
        }
        for ok in ["tokenmoth", "sippd", "my-repo", "repo.v2"] {
            assert!(!is_repo_rootish(ok), "{ok:?} should be a valid repo");
        }
    }

    #[test]
    fn parent_dir_is_separator_agnostic() {
        assert_eq!(parent_dir("D:\\tokenmoth\\src\\main.rs").as_deref(), Some("D:\\tokenmoth\\src"));
        assert_eq!(parent_dir("/a/b.txt").as_deref(), Some("/a"));
        assert_eq!(parent_dir("file.txt"), None);
    }

    #[test]
    fn resolve_repo_rejects_drive_root() {
        // A session launched from a drive root that isn't a git repo and touched
        // no resolvable files must not become the repo `D:\` / `D:` (#217).
        let no_files = HashMap::new();
        let mut counts = HashMap::new();
        counts.insert("D:\\".to_string(), 73);
        assert_eq!(resolve_repo(None, &counts, &no_files), "unknown");
        assert_eq!(resolve_repo(Some("D:\\"), &counts, &no_files), "unknown");
    }

    #[test]
    fn resolve_repo_uses_touched_files_when_cwd_is_not_a_repo() {
        // Step 3: cwd doesn't resolve, but touched files live in a real git repo.
        // The test process runs inside this repo, so "." resolves to its name —
        // exactly what attribution should pick over the non-repo launch dir.
        if let Some(expected) = git_repo_name(".") {
            let mut touched = HashMap::new();
            touched.insert(".".to_string(), 5);
            let mut counts = HashMap::new();
            counts.insert("D:\\".to_string(), 99); // dominant but not a repo
            assert_eq!(resolve_repo(None, &counts, &touched), expected);
        }
    }

    // ---- correct totals (#344) ----

    const DEMO_SESSION: &str = "11111111-1111-4111-8111-111111111111";

    fn fixture_projects() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/projects")
    }

    /// Made-up session: 2 main responses over 5 lines, one line copied in from
    /// another session, a subagent that starts with a copy of a parent line, and
    /// a subagent with a prompt over 100k tokens.
    fn parse_fixture() -> Parsed {
        let path = fixture_projects().join(format!("-home-dev-demo-app/{DEMO_SESSION}.jsonl"));
        parse_session(DEMO_SESSION, &[path], &PluginResolver::default()).unwrap()
    }

    #[test]
    fn a_response_over_several_lines_counts_once() {
        let p = parse_fixture();
        // main thread only: m1 (its first line holds a partial output count) + m2
        assert_eq!(p.model_usage["claude-opus-5-5"], [15, 20_000, 21_000, 700]);
        assert_eq!(p.turns, vec![[10, 0, 20_000, 500], [5, 20_000, 1_000, 200]]);
        assert_eq!(p.model.as_deref(), Some("claude-opus-5-5"));
    }

    #[test]
    fn subagent_files_count_in_the_totals_and_stay_separable() {
        let p = parse_fixture();
        assert_eq!([p.input, p.cread, p.ccreate, p.output], [117, 130_000, 26_000, 1_050]);
        assert_eq!(p.mcp_calls["demo"], 3, "tool calls of subagents included");
        let key = |model: &str, subagent, over_100k| BucketKey {
            model: model.to_string(),
            subagent,
            fast: false,
            over_100k,
        };
        let bucket = |input, cache_read, cache_write_5m, cache_write_1h, output| BucketTokens {
            input,
            cache_read,
            cache_write_5m,
            cache_write_1h,
            output,
        };
        assert_eq!(
            p.buckets,
            BTreeMap::from([
                (key("claude-opus-5-5", false, false), bucket(15, 20_000, 1_000, 20_000, 700)),
                (key("claude-sonnet-5-5", true, false), bucket(100, 0, 5_000, 0, 300)),
                (key("claude-haiku-5-5", true, true), bucket(2, 110_000, 0, 0, 50)),
            ])
        );
    }

    #[test]
    fn subagent_lines_in_older_layouts_are_found() {
        let dir = std::env::temp_dir().join(format!("tm_old_agents_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let line = |sid: &str, id: &str, side: bool| {
            json!({"sessionId": sid, "isSidechain": side,
                   "message": {"id": id, "model": "claude-opus-4-8", "usage": {"output_tokens": 1}}})
            .to_string()
        };
        std::fs::write(dir.join("s1.jsonl"), line("s1", "a", false) + "\n" + &line("s1", "b", true)).unwrap();
        std::fs::write(dir.join("agent-x.jsonl"), line("s1", "c", true)).unwrap();
        std::fs::write(dir.join("agent-y.jsonl"), line("s2", "d", true)).unwrap();
        let p = parse_session("s1", &[dir.join("s1.jsonl")], &PluginResolver::default()).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(p.output, 3, "main + inline sidechain + own agent file, not s2's");
        assert_eq!(p.turns.len(), 1);
    }

    #[test]
    fn lines_without_ids_fast_mode_and_forks() {
        let usage = r#""usage":{"output_tokens":5,"speed":"fast"}"#;
        let no_id = format!(r#"{{"message":{{"model":"claude-opus-5-5",{usage}}}}}"#);
        let fork = format!(r#"{{"forkedFrom":{{"sessionId":"other"}},"sessionId":"own","message":{{"id":"z",{usage}}}}}"#);
        let mut sp = SessionParser::new(Some("own"));
        sp.read(format!("{no_id}\n{no_id}\n{fork}").as_bytes(), &PluginResolver::default(), false);
        let p = sp.finish();
        assert_eq!(p.output, 10, "no id to match on: both count; the forked line does not");
        assert!(p.buckets.keys().all(|k| k.fast));
    }

    #[test]
    fn backfill_sends_one_entry_per_session_and_the_same_one_again() {
        let mut files = Vec::new();
        collect_jsonl(&fixture_projects(), &mut files);
        assert_eq!(files.len(), 3);
        files.retain(|p| is_session_file(p));
        let run = || sessions_to_send(&files, &PluginResolver::default(), None, None, &HashSet::new()).0;
        let (first, again) = (run(), run());
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].body["session_id"], json!(DEMO_SESSION));
        assert_eq!(first[0].body["output_tokens"], json!(1_050));
        assert_eq!(first[0].body, again[0].body);
    }

    #[test]
    fn a_cutoff_saved_by_an_older_counting_does_not_hide_history() {
        assert_ne!(cutoff_key("https://api.example"), "https://api.example");
        assert!(cutoff_key("https://api.example").ends_with("#v2"));
    }

    #[test]
    fn the_cutoff_is_saved_only_when_nothing_was_left_out() {
        assert!(saves_cutoff(None, None, true));
        assert!(!saves_cutoff(Some("demo-app"), None, true));
        assert!(!saves_cutoff(None, Some("2026-01-01"), true));
        assert!(!saves_cutoff(None, None, false), "older API: rows are still old estimates");
    }

    #[test]
    fn nothing_of_the_session_is_no_report_instead_of_zeros() {
        let path = fixture_projects().join(format!("-home-dev-demo-app/{DEMO_SESSION}.jsonl"));
        let resolver = PluginResolver::default();
        assert!(parse_session("another-session", std::slice::from_ref(&path), &resolver).is_none());
        assert!(parse_session(DEMO_SESSION, &[path.with_file_name("gone.jsonl")], &resolver).is_none());

        // The main file is gone, its subagents are still there.
        let dir = std::env::temp_dir().join(format!("tm_only_agents_{}", std::process::id()));
        let agents = dir.join(DEMO_SESSION).join("subagents");
        std::fs::create_dir_all(&agents).unwrap();
        let line = json!({"sessionId": DEMO_SESSION, "isSidechain": true,
                          "message": {"id": "a", "usage": {"output_tokens": 1}}});
        std::fs::write(agents.join("agent-a.jsonl"), line.to_string()).unwrap();
        let main = dir.join(format!("{DEMO_SESSION}.jsonl"));
        assert_eq!(subagent_files(DEMO_SESSION, &main).len(), 1);
        let p = parse_session(DEMO_SESSION, &[main], &resolver);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(p.is_none());
    }

    #[test]
    fn a_continuation_file_counts_with_its_session() {
        let dir = std::env::temp_dir().join(format!("tm_continued_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let line = |id: &str| {
            json!({"sessionId": "s1", "message": {"id": id, "model": format!("claude-{id}"),
                   "usage": {"output_tokens": 1}}})
            .to_string()
        };
        let (main, cont) = (dir.join("s1.jsonl"), dir.join("cont.jsonl"));
        std::fs::write(&main, line("a") + "\n" + &line("b")).unwrap();
        std::fs::write(&cont, line("b") + "\n" + &line("c")).unwrap();
        let resolver = PluginResolver::default();
        let send = |files: &[PathBuf]| sessions_to_send(files, &resolver, None, None, &HashSet::new());
        let (both, skipped) = send(&[cont.clone(), main.clone()]);
        let (alone, _) = send(std::slice::from_ref(&cont));
        let live = parse_session("s1", &live_transcripts("s1", &cont), &resolver).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!((both.len(), skipped), (1, 0));
        assert_eq!(both[0].body["output_tokens"], json!(3), "a, b, c: b once");
        assert_eq!(both[0].body["model"], json!("claude-c"), "cont.jsonl is read after s1.jsonl");
        assert_eq!(alone[0].body["session_id"], json!("s1"));
        assert_eq!(live.output, 3);
    }

    #[test]
    fn cache_writes_do_not_double_when_one_line_lacks_the_split() {
        let line = |split: &str| {
            format!(r#"{{"message":{{"id":"m","model":"claude-opus-5-5","usage":{{"cache_creation_input_tokens":2000{split}}}}}}}"#)
        };
        let split = line(r#","cache_creation":{"ephemeral_1h_input_tokens":2000}"#);
        for lines in [[line(""), split.clone()], [split, line("")]] {
            let p = parse_transcript(&lines.join("\n"), &PluginResolver::default());
            assert_eq!(p.ccreate, 2_000);
            assert!(p.buckets.values().all(|b| b.cache_write_1h == 2_000));
        }
    }
}
