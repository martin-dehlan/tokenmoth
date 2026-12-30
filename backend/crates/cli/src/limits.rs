//! `tokenmoth limits on|off|status` (#346): the weekly and 5-hour limit per repo.
//!
//! Claude Code passes the limit percentages only to its status line command, and
//! there is room for one such command. So `on` puts `tokenmoth statusline` in its
//! place, which runs the command the user had (same stdin, same output) and sends
//! the percentages in the background; `off` puts the user's command back.
//! Docs: https://code.claude.com/docs/en/statusline

use crate::{
    atomic_write, check, credentials_path, hook_session_id, load_settings, name_only, need_key,
    pick_key, resolve_key, resolve_repo, same_path, settings_path, shell_quote, user_home,
    write_credentials_file, write_settings, DEFAULT_API,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

#[derive(clap::Subcommand)]
pub enum LimitsCmd {
    /// Turn it on: your status line keeps its output, the limit percentages are sent.
    /// Uses the API key `setup` saved, because the background sender reads that one too.
    On {
        /// API base URL, e.g. http://localhost:8080 for a local stack.
        #[arg(long, default_value = DEFAULT_API)]
        api_url: String,
    },
    /// Turn it off: restores your status line and deletes the readings on the server.
    Off {
        /// API key (default: $TOKENMOTH_API_KEY, then ~/.tokenmoth/credentials).
        #[arg(long)]
        key: Option<String>,
        /// API base URL (default: the one it was turned on with).
        #[arg(long)]
        api_url: Option<String>,
    },
    /// Say whether it is on for this machine.
    Status,
}

/// Exists while the option is on. Beside settings.json, so that deleting ~/.tokenmoth
/// cannot lose the user's command.
#[derive(Serialize, Deserialize, Debug, PartialEq, Clone)]
struct State {
    api_url: String,
    /// The status line command the user had. None: there was no status line.
    command: Option<String>,
}

fn data_dir() -> anyhow::Result<PathBuf> {
    let home = user_home().ok_or_else(|| anyhow::anyhow!("could not resolve home dir"))?;
    Ok(home.join(".tokenmoth"))
}

fn state_path() -> anyhow::Result<PathBuf> {
    Ok(settings_path(false)?.with_file_name("tokenmoth-statusline.json"))
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

fn client() -> anyhow::Result<reqwest::blocking::Client> {
    Ok(reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()?)
}

fn endpoint(api_url: &str) -> String {
    format!("{}/v1/limits", api_url.trim_end_matches('/'))
}

pub fn cmd_limits(action: &LimitsCmd) -> anyhow::Result<()> {
    match action {
        LimitsCmd::On { api_url } => cmd_on(api_url),
        LimitsCmd::Off { key, api_url } => cmd_off(key.as_deref(), api_url.as_deref()),
        LimitsCmd::Status => cmd_status(),
    }
}

/// The key the background sender will find: the environment of Claude Code may lack
/// what this shell exports, so the key has to be in the credentials file. The path is
/// where to save it, when none is saved yet.
fn sender_key() -> anyhow::Result<(String, Option<PathBuf>)> {
    let key = need_key(None)?;
    let path = credentials_path().ok_or_else(|| anyhow::anyhow!("could not resolve home dir"))?;
    let saved = std::fs::read_to_string(&path).ok();
    match pick_key(None, None, saved.as_deref()) {
        Some(s) if s != key => anyhow::bail!(
            "$TOKENMOTH_API_KEY is not the key saved in {}; unset it, or save it with `tokenmoth setup`. Nothing was changed.",
            path.display()
        ),
        saved => Ok((key, saved.is_none().then_some(path))),
    }
}

fn cmd_on(api_url: &str) -> anyhow::Result<()> {
    let path = settings_path(false)?;
    let bin = std::env::current_exe()?.to_string_lossy().into_owned();
    // A settings file this cannot change fails before anything is turned on.
    install(&mut load_settings(&path)?, &bin, read_json(&state_path()?))?;
    let (key, save_to) = sender_key()?;

    // The server first: an API that does not know the option must not cost a status line.
    let res = client()?
        .post(endpoint(api_url))
        .bearer_auth(&key)
        .json(&json!({}))
        .send()?;
    if res.status() == reqwest::StatusCode::NOT_FOUND {
        anyhow::bail!(
            "this API does not support limits yet; update it first. Nothing was changed."
        );
    }
    check(res)?;
    if let Some(path) = save_to {
        write_credentials_file(&path, &key)?; // only a key the server accepted
    }

    // Read again: Claude Code or the user may have written the file during the request.
    let mut root = load_settings(&path)?;
    let command = install(&mut root, &bin, read_json(&state_path()?))?;
    // The user's command is saved before the settings change, so it can't get lost between.
    let state = State {
        api_url: api_url.to_string(),
        command,
    };
    write_state(&state)?;
    write_settings(&path, &root)?;

    println!("✓ limits per repo are on for this machine");
    match &state.command {
        Some(c) => println!("  your status line keeps running: {c}"),
        None => println!("  you had no status line; it now shows your 5-hour and weekly limit"),
    }
    println!("  sent when a percentage changes: session id, repo name, the two percentages and their reset times");
    println!("  needs a claude.ai subscription (Pro or Max); the first numbers come with Claude Code's next response");
    println!("  turn it off: tokenmoth limits off");
    if cfg!(windows) {
        println!("  turn it off before you remove tokenmoth or clear the npx cache, else the status line stays empty");
    }
    Ok(())
}

fn write_state(state: &State) -> anyhow::Result<()> {
    atomic_write(
        &state_path()?,
        &(serde_json::to_string_pretty(state)? + "\n"),
        Some(0o600),
    )
}

fn cmd_off(key: Option<&str>, api_url: Option<&str>) -> anyhow::Result<()> {
    let saved = read_json::<State>(&state_path()?);
    let path = settings_path(false)?;
    let mut root = load_settings(&path)?;
    if restore_status_line(&mut root)? {
        write_settings(&path, &root)?;
        println!("✓ status line restored in {}", path.display());
    }
    // Never guess the server: the key would go to an API it does not belong to.
    let Some(api_url) = api_url.or(saved.as_ref().map(|s| s.api_url.as_str())) else {
        println!("limits per repo are off on this machine. To delete readings on a server, add --api-url");
        return Ok(());
    };
    let deleted = need_key(key).and_then(|key| {
        check(
            client()?
                .delete(endpoint(api_url))
                .bearer_auth(key)
                .send()?,
        )
    });
    if let Err(e) = deleted {
        // The state file stays: it holds the API URL for the next try.
        anyhow::bail!("nothing is sent any more, but the readings on the server were not deleted ({e}); run `tokenmoth limits off` again");
    }
    forget()?;
    println!("✓ limits per repo are off; the readings on the server are deleted");
    println!("  another machine you turned it on for sends nothing that is kept; run it there to restore its status line");
    Ok(())
}

fn cmd_status() -> anyhow::Result<()> {
    let path = settings_path(false)?;
    let ours = status_command(&load_settings(&path)?).is_some_and(is_ours);
    match (read_json::<State>(&state_path()?), ours) {
        (Some(s), true) => println!("limits per repo: on → {}", s.api_url),
        (None, false) => println!("limits per repo: off. Turn it on: tokenmoth limits on"),
        // Another tool or the user replaced the status line since.
        _ => println!(
            "limits per repo: incomplete, nothing is sent. Run `tokenmoth limits on` or `tokenmoth limits off`"
        ),
    }
    Ok(())
}

/// Puts the user's status line back in `root` (the user settings). True = changed.
/// A status line that is not ours stays as it is.
pub fn restore_status_line(root: &mut Value) -> anyhow::Result<bool> {
    restore(root, read_json(&state_path()?), cfg!(windows))
}

/// `uninstall`: deletes the local state and names the server that still holds readings.
pub fn forget_and_say() -> anyhow::Result<()> {
    if let Some(api_url) = forget()? {
        println!("  your limit readings stay on the server; delete them with: tokenmoth limits off --api-url {api_url}");
    }
    Ok(())
}

/// Deletes the local state, after the settings no longer point to it. Returns the API
/// it sent to, if it was on.
fn forget() -> anyhow::Result<Option<String>> {
    let api_url = read_json::<State>(&state_path()?).map(|s| s.api_url);
    for path in [state_path()?, sent_path()?] {
        match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    }
    Ok(api_url)
}

/// `setup` for another server, called before it saves the new key: that key must never
/// go to the old server, neither with a reading nor with `limits off`.
pub fn move_server(api_url: &str) -> anyhow::Result<()> {
    let Some(mut state) = read_json::<State>(&state_path()?) else {
        return Ok(());
    };
    if state.api_url != api_url {
        let old = std::mem::replace(&mut state.api_url, api_url.to_string());
        write_state(&state)?;
        println!("⚠ limits per repo now go to {api_url}; turn them on there: tokenmoth limits on --api-url {api_url}");
        println!("  readings sent before stay on {old}");
    }
    Ok(())
}

/// `setup` from another binary moves the status line along. True = `root` changed.
pub fn refresh(root: &mut Value, bin: &str) -> anyhow::Result<bool> {
    let Some(state) = read_json::<State>(&state_path()?) else {
        return Ok(false);
    };
    if !status_command(root).is_some_and(is_ours) {
        return Ok(false);
    }
    let before = root.clone();
    install(root, bin, Some(state))?;
    Ok(*root != before)
}

// ---- settings.json (pure) ---------------------------------------------------

const FALLBACK: &str = " || sh -c ";

/// The command for settings.json. The part after `||` runs the user's status line when
/// this binary is gone (npx cache cleared, package removed) or the state file is.
fn wrapper(bin: &str, original: Option<&str>) -> String {
    let run = format!("{} statusline", shell_quote(bin));
    match original {
        Some(c) => format!("{run}{FALLBACK}{}", shell_quote(c)),
        None => run,
    }
}

/// Windows: Claude Code runs the command in Git Bash or, without it, in PowerShell. The
/// two share no way to run a quoted path and PowerShell 5.1 has no `||`, so this is a
/// plain path with forward slashes and no fallback. `~` covers a user name with a space.
fn windows_wrapper(bin: &str, home: &str) -> anyhow::Result<String> {
    let (bin, home) = (bin.replace('\\', "/"), home.replace('\\', "/"));
    let plain = |p: &str| shell_quote(p) == p;
    if plain(&bin) {
        return Ok(format!("{bin} statusline"));
    }
    match bin.strip_prefix(home.trim_end_matches('/')).filter(|r| r.starts_with('/') && plain(r)) {
        Some(rest) => Ok(format!("~{rest} statusline")),
        None => anyhow::bail!(
            "the path of this program has a space or a special character ({bin}), which a status line cannot run on Windows. Install tokenmoth in another folder. Nothing was changed."
        ),
    }
}

/// The home `~` may stand for. PowerShell expands it from USERPROFILE, Git Bash from HOME,
/// else HOMEDRIVE + HOMEPATH, else the system. Empty (no `~`) when one of them differs.
fn tilde_home(
    user: Option<PathBuf>,
    system: Option<PathBuf>,
    var: impl Fn(&str) -> Option<String>,
) -> String {
    let text = |p: Option<PathBuf>| p.unwrap_or_default().to_string_lossy().into_owned();
    let user = text(user);
    let get = |k: &str| var(k).filter(|v| !v.is_empty());
    let git_bash =
        get("HOME").or_else(|| Some(format!("{}{}", get("HOMEDRIVE")?, get("HOMEPATH")?)));
    if same_path(&user, &text(system)) && git_bash.is_none_or(|h| same_path(&user, &h)) {
        user
    } else {
        String::new()
    }
}

fn is_ours(command: &str) -> bool {
    let run = command
        .split(FALLBACK)
        .next()
        .unwrap_or("")
        .replace(['\'', '"'], "");
    run.ends_with("tokenmoth statusline") || run.ends_with("tokenmoth.exe statusline")
}

/// The user's command inside our own one, for when the state file is gone.
fn embedded(command: &str) -> Option<String> {
    let quoted = command.split_once(FALLBACK)?.1;
    let inner = quoted.strip_prefix('\'').and_then(|q| q.strip_suffix('\''));
    Some(inner.map_or_else(|| quoted.to_string(), |q| q.replace(r"'\''", "'")))
}

fn status_command(root: &Value) -> Option<&str> {
    root.get("statusLine")?.get("command")?.as_str()
}

/// Points `statusLine` to `bin` and returns the user's own command to save. Every
/// other key of `statusLine` (padding, refreshInterval) stays. `saved` is the state of
/// an earlier `on`, used only while the status line is still ours.
fn install(root: &mut Value, bin: &str, saved: Option<State>) -> anyhow::Result<Option<String>> {
    let obj = root
        .as_object_mut()
        .ok_or_else(|| anyhow::anyhow!("settings root is not a JSON object"))?;
    let line = obj.entry("statusLine").or_insert(Value::Null);
    let original = if line.is_null() {
        *line = json!({ "type": "command" });
        None
    } else {
        let command = line.get("command").and_then(Value::as_str);
        match command.filter(|_| line.get("type").is_none_or(|t| t == "command")) {
            Some(c) if is_ours(c) => original_of(c, saved, cfg!(windows))?,
            Some(c) => Some(c.to_string()),
            None => {
                anyhow::bail!("`statusLine` in your settings is not a command; nothing was changed")
            }
        }
    };
    let command = if cfg!(windows) {
        windows_wrapper(bin, &tilde_home(user_home(), dirs::home_dir(), |k| std::env::var(k).ok()))?
    } else {
        wrapper(bin, original.as_deref())
    };
    line["command"] = json!(command);
    Ok(original)
}

/// The user's command behind our own one. Without the state file it is read from our
/// command; a Windows one does not hold it, and then nothing is guessed.
fn original_of(ours: &str, state: Option<State>, windows: bool) -> anyhow::Result<Option<String>> {
    match state {
        Some(s) => Ok(s.command),
        None if windows => anyhow::bail!(
            "tokenmoth-statusline.json is missing, so the status line you had before is unknown. Set `statusLine` in your Claude Code settings yourself, or remove it, and run this again. Nothing was changed."
        ),
        None => Ok(embedded(ours)),
    }
}

fn restore(root: &mut Value, state: Option<State>, windows: bool) -> anyhow::Result<bool> {
    let Some(ours) = status_command(root).filter(|c| is_ours(c)) else {
        return Ok(false);
    };
    match original_of(ours, state, windows)? {
        Some(c) => root["statusLine"]["command"] = json!(c),
        None => {
            root.as_object_mut().map(|o| o.remove("statusLine"));
        }
    }
    Ok(true)
}

// ---- `tokenmoth statusline`, run by Claude Code -------------------------------

/// Runs on every status line update. Without the state file it fails before it
/// reads stdin, so the `||` part of the command takes over; after that it always
/// succeeds, so the user's command never runs twice.
pub fn cmd_statusline(send: bool) -> anyhow::Result<()> {
    let Some(state) = read_json::<State>(&state_path()?) else {
        anyhow::bail!("limits are off on this machine");
    };
    let mut input = Vec::new();
    let _ = std::io::stdin().read_to_end(&mut input);
    let status: Value = serde_json::from_slice(&input).unwrap_or(Value::Null);
    if send {
        if cfg!(windows) && std::env::var_os(RELAYED).is_none() {
            return spawn_sender(&input, true).map(drop);
        }
        return send_reading(&state.api_url, &status);
    }

    // Started before the sender and read after it: neither waits for the other.
    let child = state.command.as_deref().map(|c| spawn_original(c, &input));
    let _ = send_in_background(&status, &input);
    let out = match child {
        // A failed command shows nothing, as it would without us.
        Some(c) => match c.and_then(|c| c.wait_with_output()) {
            Ok(o) if o.status.success() => o.stdout,
            _ => Vec::new(),
        },
        None => own_line(&status).into_bytes(),
    };
    let _ = std::io::stdout().write_all(&out);
    Ok(())
}

fn spawn_original(command: &str, input: &[u8]) -> std::io::Result<std::process::Child> {
    // On Windows, Claude Code uses Git Bash (which sets MSYSTEM) or else PowerShell.
    let mut cmd = if cfg!(windows) && std::env::var_os("MSYSTEM").is_none() {
        let mut c = Command::new("powershell");
        c.args(["-NoProfile", "-Command", command]);
        c
    } else {
        let mut c = Command::new("sh");
        c.args(["-c", command]);
        c
    };
    let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(input); // a command may ignore its input
    }
    Ok(child)
}

/// The status line of someone who had none.
fn own_line(status: &Value) -> String {
    let part = |key: &str, label: &str| {
        let pct = status
            .pointer(&format!("/rate_limits/{key}/used_percentage"))?
            .as_f64()?;
        Some(format!("{label} {pct:.0}%"))
    };
    let parts: Vec<String> = [part("five_hour", "5h"), part("seven_day", "week")]
        .into_iter()
        .flatten()
        .collect();
    if parts.is_empty() {
        String::new()
    } else {
        format!("limits: {}\n", parts.join(" · "))
    }
}

// ---- sending ------------------------------------------------------------------

/// PRIVACY: everything a reading sends. The session id, the repo's name and, per
/// window, the percentage and reset time. The status line input also holds paths,
/// the model, cost and more: none of it goes into the body. None = nothing to send.
fn reading_body(status: &Value, repo: &str) -> Option<Value> {
    let mut body = Map::new();
    for key in ["five_hour", "seven_day"] {
        let Some(w) = status.get("rate_limits").and_then(|r| r.get(key)) else {
            continue;
        };
        if let (Some(pct), Some(resets_at)) = (
            w.get("used_percentage").and_then(Value::as_f64),
            w.get("resets_at").and_then(Value::as_f64),
        ) {
            // One decimal and whole minutes: no new reading for noise.
            let pct = (pct * 10.0).round() / 10.0;
            let resets_at = (resets_at / 60.0).round() as i64 * 60;
            body.insert(
                key.into(),
                json!({ "used_percentage": pct, "resets_at": resets_at }),
            );
        }
    }
    if body.is_empty() {
        return None;
    }
    body.insert("session_id".into(), json!(hook_session_id(status)?));
    body.insert("repo".into(), json!(name_only(repo)));
    Some(Value::Object(body))
}

/// The same name the session has in the repository list, so repo groups apply.
fn reading_repo(status: &Value) -> String {
    let cwd = status
        .pointer("/workspace/current_dir")
        .or_else(|| status.get("cwd"));
    resolve_repo(
        cwd.and_then(Value::as_str),
        &HashMap::new(),
        &HashMap::new(),
    )
}

fn send_reading(api_url: &str, status: &Value) -> anyhow::Result<()> {
    if let (Some(key), Some(body)) = (
        resolve_key(None),
        reading_body(status, &reading_repo(status)),
    ) {
        client()?
            .post(endpoint(api_url))
            .bearer_auth(key)
            .json(&body)
            .send()?;
    }
    Ok(())
}

/// The last reading of each session, so only a changed one is sent.
fn sent_path() -> anyhow::Result<PathBuf> {
    Ok(data_dir()?.join("limits-sent.json"))
}

const MAX_SENT_SESSIONS: usize = 50;

/// Notes `body` as sent; false when the session's last reading was the same. The
/// oldest session is dropped when the list is full.
fn is_new(sent: &mut Vec<(String, Value)>, body: &Value) -> bool {
    let id = body["session_id"].as_str().unwrap_or_default();
    // The directory can change mid-session, so it is not compared here: the next
    // changed percentage goes to the new repo.
    let windows = json!([body.get("five_hour"), body.get("seven_day")]);
    if sent.iter().any(|(s, w)| s == id && *w == windows) {
        return false;
    }
    sent.retain(|(s, _)| s != id);
    sent.push((id.to_string(), windows));
    let extra = sent.len().saturating_sub(MAX_SENT_SESSIONS);
    sent.drain(..extra);
    true
}

/// Claude Code cancels a status line command when the next update comes, so the
/// request runs in a process of its own. Noted once that one has its input and not when
/// it succeeded: with the API down, each reading is tried once, and the next one carries
/// the newer percentage anyway.
fn send_in_background(status: &Value, input: &[u8]) -> anyhow::Result<()> {
    let Some(body) = reading_body(status, "") else {
        return Ok(());
    };
    let path = sent_path()?;
    let mut sent: Vec<(String, Value)> = read_json(&path).unwrap_or_default();
    if !is_new(&mut sent, &body) {
        return Ok(());
    }
    let mut child = spawn_sender(input, false)?;
    if cfg!(windows) {
        child.wait()?; // the relay, gone as soon as it started the sender
    }
    atomic_write(&path, &serde_json::to_string(&sent)?, Some(0o600))
}

/// Set for the process that sends, on Windows.
const RELAYED: &str = "TOKENMOTH_RELAYED";

/// Starts `statusline --send` where the cancel cannot reach it. Unix: a process group of
/// its own. Windows ends every process below the status line, found through their parents,
/// so the first `--send` only starts a second one and exits: that one has no parent left.
fn spawn_sender(input: &[u8], relayed: bool) -> anyhow::Result<std::process::Child> {
    let mut cmd = Command::new(std::env::current_exe()?);
    cmd.args(["statusline", "--send"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if relayed {
        cmd.env(RELAYED, "1");
    }
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    let mut child = cmd.spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(input);
    }
    Ok(child)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{assert_no_path, PATHS};

    // Windows refuses a path with a space (see `windows_wrapper`).
    const BIN: &str = if cfg!(windows) {
        "C:/tools/tokenmoth.exe"
    } else {
        "/opt/my tools/tokenmoth"
    };

    /// Made-up numbers, in the shape of the documented status line input.
    fn status(session: &str, five: f64, week: f64) -> Value {
        json!({
            "session_id": session,
            "transcript_path": "/Users/moth/.claude/projects/x/y.jsonl",
            "cwd": "/Users/moth/secret-client/app",
            "model": { "id": "claude-opus-5-5", "display_name": "Opus" },
            "workspace": { "current_dir": "/Users/moth/secret-client/app",
                "project_dir": "/Users/moth/secret-client/app",
                "repo": { "host": "github.com", "owner": "secret-client", "name": "app" } },
            "cost": { "total_cost_usd": 1.5 },
            "rate_limits": {
                "five_hour": { "used_percentage": five, "resets_at": 1_800_003_599 },
                "seven_day": { "used_percentage": week, "resets_at": 1_800_300_000 }
            }
        })
    }

    #[test]
    fn on_and_off_leave_the_settings_as_they_were() {
        for original in [
            json!({}),
            json!({ "model": "opus", "statusLine": { "type": "command", "command": "~/line.sh" } }),
            json!({ "statusLine": { "type": "command", "padding": 2, "refreshInterval": 5,
                "command": "jq -r '\"it'\\''s \" + .model.id' | tr a-z A-Z || true # end" } }),
        ] {
            let command = status_command(&original).map(str::to_string);
            let mut root = original.clone();
            assert_eq!(install(&mut root, BIN, None).unwrap(), command);
            assert!(is_ours(status_command(&root).unwrap()), "{root}");
            assert_eq!(
                root["statusLine"].get("padding"),
                original["statusLine"].get("padding")
            );

            let state = State {
                api_url: "http://x".into(),
                command: command.clone(),
            };

            // On again, from another binary: the user's command is kept, not our own one.
            for saved in [Some(state.clone()), None] {
                if saved.is_some() || cfg!(unix) {
                    assert_eq!(
                        install(&mut root, "/new/tokenmoth", saved).unwrap(),
                        command
                    );
                    assert!(status_command(&root)
                        .unwrap()
                        .starts_with("/new/tokenmoth statusline"));
                }
            }

            let mut lost = root.clone();
            assert!(restore(&mut root, Some(state), false).unwrap());
            assert_eq!(root, original);
            let before = lost.clone();
            assert!(
                restore(&mut lost, None, true).is_err(),
                "Windows: unknown, so not deleted"
            );
            assert_eq!(lost, before);
            if cfg!(unix) {
                assert!(
                    restore(&mut lost, None, false).unwrap(),
                    "without the state file"
                );
                assert_eq!(lost, original);
            }
        }
    }

    #[test]
    fn a_status_line_changed_since_is_wrapped_by_on_and_untouched_by_off() {
        let mut root = json!({ "statusLine": { "type": "command", "command": "new.sh" } });
        let old = State {
            api_url: "http://x".into(),
            command: Some("old.sh".into()),
        };
        let before = root.clone();
        assert!(!restore(&mut root, Some(old.clone()), false).unwrap());
        assert_eq!(root, before);
        assert_eq!(
            install(&mut root, BIN, Some(old)).unwrap().as_deref(),
            Some("new.sh")
        );
    }

    #[test]
    fn a_status_line_that_is_no_command_is_refused() {
        for line in [
            json!("x"),
            json!({ "type": "other", "command": "a" }),
            json!({ "type": "command" }),
        ] {
            let mut root = json!({ "statusLine": line });
            let before = root.clone();
            assert!(install(&mut root, BIN, None).is_err());
            assert_eq!(root, before);
        }
    }

    #[test]
    fn only_our_own_command_is_ours() {
        assert!(is_ours("/a/tokenmoth statusline"));
        assert!(is_ours("'C:/My Tools/tokenmoth.exe' statusline"));
        assert!(!is_ours("~/line.sh || sh -c 'tokenmoth statusline'"));
        assert!(!is_ours("tokenmoth report"));
        assert!(!is_ours("~/tokenmoth statusline-mine.sh"));
    }

    #[test]
    fn on_windows_only_a_path_both_shells_can_run() {
        let at = |bin: &str, home: &str| windows_wrapper(bin, home).ok();
        assert_eq!(
            at(r"C:\bin\tokenmoth.exe", r"C:\Users\moth").as_deref(),
            Some("C:/bin/tokenmoth.exe statusline")
        );
        for home in [r"C:\Users\Jane Doe", r"C:\Users\Jörg"] {
            let bin = format!(r"{home}\npm\tokenmoth.exe");
            let command = at(&bin, home).unwrap();
            assert_eq!(command, "~/npm/tokenmoth.exe statusline");
            assert!(is_ours(&command));
        }
        assert_eq!(at(r"C:\My Tools\tokenmoth.exe", r"C:\Users\moth"), None);
        assert_eq!(
            at(r"C:\Users\Jane Doe2\tokenmoth.exe", r"C:\Users\Jane Doe"),
            None
        );
        // One of the variables moved: the shells disagree on `~`, so it is not used.
        let jane = r"C:\Users\Jane Doe";
        let home = |user: &str, vars: &[(&str, &str)]| {
            tilde_home(Some(user.into()), Some(jane.into()), |k| {
                vars.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string())
            })
        };
        let drive = |d| [("HOMEDRIVE", d), ("HOMEPATH", r"\Users\Jane Doe")];
        assert_eq!(home(jane, &[]), jane);
        assert_eq!(home(jane, &[("HOME", "C:/Users/Jane Doe/")]), jane);
        assert_eq!(home(jane, &drive("C:")), jane);
        assert_eq!(home(jane, &drive("H:")), "");
        assert_eq!(home(jane, &[("HOME", r"H:\")]), "");
        assert_eq!(home(r"D:\Other Home", &[]), "");
        assert_eq!(at(r"D:\Other Home\tokenmoth.exe", ""), None);
    }

    #[cfg(unix)]
    #[test]
    fn the_users_command_runs_when_our_binary_is_gone() {
        let command = wrapper("/nowhere/tokenmoth", Some("read -r a; echo \"it's $a\""));
        let out = spawn_original(&command, b"input\n")
            .unwrap()
            .wait_with_output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), "it's input\n");
    }

    #[cfg(unix)]
    #[test]
    fn the_users_command_gets_the_input_and_keeps_its_bytes() {
        let out = spawn_original("cat; printf '\\033[31mred'", b"{\"a\":1}")
            .unwrap()
            .wait_with_output()
            .unwrap();
        assert_eq!(out.stdout, b"{\"a\":1}\x1b[31mred");
        // One that never reads its input is no problem.
        assert!(spawn_original("exit 3", b"{}")
            .unwrap()
            .wait_with_output()
            .is_ok());
    }

    #[test]
    fn reading_body_only_whitelisted_fields_no_path() {
        for (path, name) in PATHS {
            let body = reading_body(&status("s1", 12.34, 50.0), path).unwrap();
            assert_eq!(
                body,
                json!({ "session_id": "s1", "repo": name,
                    "five_hour": { "used_percentage": 12.3, "resets_at": 1_800_003_600 },
                    "seven_day": { "used_percentage": 50.0, "resets_at": 1_800_300_000 } })
            );
            assert_no_path(&body);
            assert!(
                reading_body(&status(path, 1.0, 1.0), "app").is_none_or(|b| {
                    assert_no_path(&b);
                    true
                })
            );
        }
    }

    #[test]
    fn no_limits_no_reading() {
        let mut s = status("s1", 1.0, 2.0);
        s["rate_limits"]["five_hour"] = Value::Null;
        let body = reading_body(&s, "app").unwrap();
        assert!(body.get("five_hour").is_none() && body.get("seven_day").is_some());
        assert_eq!(own_line(&s), "limits: week 2%\n");
        // An API key account, or before the first response.
        s.as_object_mut().unwrap().remove("rate_limits");
        assert!(reading_body(&s, "app").is_none());
        assert_eq!(own_line(&s), "");
        assert!(reading_body(&Value::Null, "app").is_none());
    }

    #[test]
    fn only_a_changed_reading_is_sent() {
        let mut sent = Vec::new();
        let body = |id: &str, pct| reading_body(&status(id, pct, 50.0), "app").unwrap();
        assert!(is_new(&mut sent, &body("a", 1.0)));
        assert!(!is_new(&mut sent, &body("a", 1.01)), "same after rounding");
        assert!(
            is_new(&mut sent, &body("b", 1.0)),
            "another session's first reading"
        );
        assert!(is_new(&mut sent, &body("a", 2.0)));
        for i in 0..MAX_SENT_SESSIONS {
            assert!(is_new(&mut sent, &body(&format!("n{i}"), 1.0)));
        }
        assert_eq!(sent.len(), MAX_SENT_SESSIONS);
    }
}
