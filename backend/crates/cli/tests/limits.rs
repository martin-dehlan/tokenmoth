//! `tokenmoth limits` as a user runs it: the real binary, a temporary home folder and a
//! local stand-in for the API. All numbers are made up. On Windows the status line runs
//! in Git Bash, as in Claude Code, so `sh` has to be on the PATH.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::time::Duration;

const BIN: &str = env!("CARGO_BIN_EXE_tokenmoth");

/// Answers 202 to everything and passes on "METHOD path body". `during` runs while the
/// client waits for the answer.
fn api(during: impl Fn() + Send + 'static) -> (String, Receiver<String>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut reader = BufReader::new(stream.unwrap());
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
            let mut body = vec![0; len];
            reader.read_exact(&mut body).unwrap();
            let line = first.trim().trim_end_matches(" HTTP/1.1");
            let _ = tx.send(format!("{line} {}", String::from_utf8(body).unwrap()));
            during();
            let _ = write!(
                reader.get_mut(),
                "HTTP/1.1 202 Accepted\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
            );
        }
    });
    (url, rx)
}

struct Home(PathBuf);

impl Home {
    fn new(name: &str, settings: &Value) -> Home {
        let dir = std::env::temp_dir().join(format!("tm_limits_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for sub in [".claude", ".tokenmoth", "client/app"] {
            std::fs::create_dir_all(dir.join(sub)).unwrap();
        }
        std::fs::write(dir.join(".tokenmoth/credentials"), "tm_test\n").unwrap();
        let home = Home(dir);
        home.write(settings);
        home
    }
    fn write(&self, settings: &Value) {
        std::fs::write(self.0.join(".claude/settings.json"), settings.to_string()).unwrap();
    }
    fn settings(&self) -> Value {
        let text = std::fs::read_to_string(self.0.join(".claude/settings.json")).unwrap();
        serde_json::from_str(&text).unwrap()
    }
    fn state(&self) -> PathBuf {
        self.0.join(".claude/tokenmoth-statusline.json")
    }
    fn command(&self, program: &str, args: &[&str]) -> Command {
        let mut c = Command::new(program);
        c.args(args)
            .env("HOME", &self.0)
            .env("USERPROFILE", &self.0)
            .env_remove("TOKENMOTH_API_KEY")
            .current_dir(&self.0);
        c
    }
    fn run(&self, args: &[&str]) -> Output {
        self.command(BIN, args).output().unwrap()
    }
    fn ok(&self, args: &[&str]) -> String {
        let out = self.run(args);
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    }
    /// What Claude Code does on an update: runs the configured command with the input.
    fn status_line(&self, week: f64) -> String {
        let mut shell = self.command("sh", &["-c"]);
        shell.env("MSYSTEM", "MINGW64"); // Git Bash sets it; no effect elsewhere
        self.status_line_in(shell, week)
    }
    fn status_line_in(&self, shell: Command, week: f64) -> String {
        self.status_line_at(shell, self.0.join("client/app"), week)
    }
    fn status_line_at(&self, mut shell: Command, cwd: PathBuf, week: f64) -> String {
        let input = json!({ "session_id": "s1", "cwd": cwd, "workspace": { "current_dir": cwd },
            "rate_limits": { "seven_day": { "used_percentage": week, "resets_at": 1_900_000_000 } } });
        let settings = self.settings();
        let command = settings["statusLine"]["command"].as_str().unwrap();
        let mut child = shell
            .arg(command)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("the shell on the PATH (Windows: run the tests from Git Bash)");
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.to_string().as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success());
        String::from_utf8(out.stdout).unwrap()
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn next(rx: &Receiver<String>) -> String {
    rx.recv_timeout(Duration::from_secs(20)).expect("a request")
}

fn mine() -> Value {
    json!({ "model": "opus", "statusLine":
        { "type": "command", "padding": 1, "command": "cat >/dev/null; echo \"it's mine\"" } })
}

#[test]
fn on_a_reading_and_off() {
    let (url, rx) = api(|| {});
    let home = Home::new("cycle", &mine());
    for _ in 0..2 {
        home.ok(&["limits", "on", "--api-url", &url]);
        assert_eq!(next(&rx), "POST /v1/limits {}");
    }
    assert!(home
        .ok(&["limits", "status"])
        .contains(&format!("on → {url}")));

    assert_eq!(home.status_line(12.34), "it's mine\n");
    let sent = next(&rx);
    let body: Value = serde_json::from_str(sent.strip_prefix("POST /v1/limits ").unwrap()).unwrap();
    assert_eq!(
        body,
        json!({ "session_id": "s1", "repo": "app",
            "seven_day": { "used_percentage": 12.3, "resets_at": 1_900_000_020 } })
    );
    // The same numbers again: shown, not sent. The next request is the one of `off`.
    assert_eq!(home.status_line(12.34), "it's mine\n");

    home.ok(&["limits", "off"]);
    assert_eq!(next(&rx), "DELETE /v1/limits ");
    assert_eq!(home.settings(), mine());
    assert!(!home.state().exists());
}

/// PRIVACY: a home folder's name is a username, whichever variable names the folder.
#[test]
fn a_session_in_either_home_folder_has_no_repo_name() {
    let (url, rx) = api(|| {});
    let home = Home::new("homes", &mine());
    home.ok(&["limits", "on", "--api-url", &url]);
    next(&rx);
    let other = home.0.join("Jane Doe");
    std::fs::create_dir_all(&other).unwrap();
    // The CLI's own home is HOME on Unix and USERPROFILE on Windows; the other one varies.
    let var = if cfg!(windows) { "HOME" } else { "USERPROFILE" };
    for (cwd, week) in [(home.0.clone(), 1.0), (other.clone(), 2.0)] {
        let mut shell = home.command("sh", &["-c"]);
        shell.env("MSYSTEM", "MINGW64").env(var, &other);
        assert_eq!(home.status_line_at(shell, cwd, week), "it's mine\n");
        let sent = next(&rx);
        assert!(sent.contains("\"repo\":\"unknown\""), "{sent}");
    }
}

/// Without Git Bash, Claude Code on Windows runs the status line in PowerShell.
#[cfg(windows)]
#[test]
fn a_reading_in_powershell() {
    let (url, rx) = api(|| {});
    let mine = json!({ "statusLine": { "type": "command",
        "command": "$in = [Console]::In.ReadToEnd() | ConvertFrom-Json; Write-Output \"it's $($in.session_id)\"" } });
    let home = Home::new("powershell", &mine);
    home.ok(&["limits", "on", "--api-url", &url]);
    next(&rx);
    let mut shell = home.command("powershell", &["-NoProfile", "-Command"]);
    shell.env_remove("MSYSTEM");
    assert_eq!(home.status_line_in(shell, 7.0).trim_end(), "it's s1");
    assert!(next(&rx).contains("\"used_percentage\":7.0"));
    home.ok(&["limits", "off"]);
    assert_eq!(next(&rx), "DELETE /v1/limits ");
    assert_eq!(home.settings(), mine);
}

/// Claude Code ends a running status line, with every process below it, when the next
/// update comes. The sender has to outlive that, or the reading is lost.
#[cfg(windows)]
#[test]
fn a_cancelled_status_line_does_not_stop_the_sender() {
    let (url, rx) = api(|| {});
    let slow = json!({ "statusLine": { "type": "command", "command": "sleep 20" } });
    let home = Home::new("cancel", &slow);
    home.ok(&["limits", "on", "--api-url", &url]);
    next(&rx);
    // From here an API that never answers, so the sender waits for it.
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let state = std::fs::read_to_string(home.state()).unwrap();
    let silent_url = format!("http://{}", silent.local_addr().unwrap());
    std::fs::write(home.state(), state.replace(&url, &silent_url)).unwrap();

    let input = json!({ "session_id": "s1", "cwd": home.0,
        "rate_limits": { "seven_day": { "used_percentage": 5, "resets_at": 1_900_000_000 } } });
    let mut line = home
        .command(BIN, &["statusline"])
        .env("MSYSTEM", "MINGW64")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = line.stdin.take().unwrap();
    stdin.write_all(input.to_string().as_bytes()).unwrap();
    drop(stdin);
    let (mut sender, _) = silent.accept().unwrap();
    let pid = line.id().to_string();
    let killed = Command::new("taskkill")
        .args(["/T", "/F", "/PID", &pid])
        .output()
        .unwrap();
    assert!(killed.status.success(), "{killed:?}");
    let _ = line.wait();
    // Reads the request, then waits: a living sender keeps the connection open.
    sender
        .set_read_timeout(Some(Duration::from_secs(1)))
        .unwrap();
    let end = loop {
        match sender.read(&mut [0; 4096]) {
            Ok(0) => break "closed".to_string(),
            Ok(_) => {}
            Err(e) => break format!("{:?}", e.kind()),
        }
    };
    assert_eq!(end, "TimedOut", "the sender was killed");
}

#[test]
fn a_change_made_during_the_request_survives() {
    let settings = std::sync::Arc::new(std::sync::Mutex::new(None::<PathBuf>));
    let path = settings.clone();
    let new = json!({ "permissions": { "allow": ["x"] },
        "statusLine": { "type": "command", "command": "echo newer" } });
    let written = new.to_string();
    let (url, _rx) = api(move || {
        std::fs::write(path.lock().unwrap().as_ref().unwrap(), &written).unwrap();
    });
    let home = Home::new("race", &mine());
    *settings.lock().unwrap() = Some(home.0.join(".claude/settings.json"));
    home.ok(&["limits", "on", "--api-url", &url]);
    assert_eq!(home.settings()["permissions"], new["permissions"]);
    assert_eq!(home.status_line(1.0), "newer\n");
}

#[test]
fn an_unreachable_api_changes_nothing_on_and_still_turns_off() {
    let home = Home::new("down", &mine());
    let down = "http://127.0.0.1:1";
    assert!(!home
        .run(&["limits", "on", "--api-url", down])
        .status
        .success());
    assert_eq!(home.settings(), mine());
    assert!(!home.state().exists());

    let (url, rx) = api(|| {});
    home.ok(&["limits", "on", "--api-url", &url]);
    next(&rx);
    let out = home.run(&["limits", "off", "--api-url", down]);
    assert!(
        !out.status.success(),
        "the readings are still there, so it says so"
    );
    assert_eq!(home.settings(), mine());
    home.ok(&["limits", "off"]); // knows the server from the state file
    assert_eq!(next(&rx), "DELETE /v1/limits ");
}

// Not on Windows: there the command has no fallback (see `windows_wrapper`).
#[cfg(unix)]
#[test]
fn the_users_status_line_outlives_our_files() {
    let (url, rx) = api(|| {});
    let home = Home::new("lost", &mine());
    home.ok(&["limits", "on", "--api-url", &url]);
    next(&rx);
    std::fs::remove_dir_all(home.0.join(".tokenmoth")).unwrap();
    std::fs::remove_file(home.state()).unwrap();
    assert_eq!(home.status_line(5.0), "it's mine\n");
    let out = home.ok(&["uninstall"]);
    assert!(out.contains("status line is restored"), "{out}");
    assert_eq!(home.settings(), mine());
}

#[test]
fn uninstall_restores_and_names_the_server_that_still_has_readings() {
    let (url, rx) = api(|| {});
    let home = Home::new("uninstall", &json!({}));
    home.ok(&["limits", "on", "--api-url", &url]);
    next(&rx);
    assert_eq!(home.status_line(33.0), "limits: week 33%\n");
    let out = home.ok(&["uninstall"]);
    assert!(
        out.contains(&format!("limits off --api-url {url}")),
        "{out}"
    );
    assert_eq!(home.settings(), json!({}));
    assert!(!home.state().exists());

    // Also when the user replaced the status line since.
    home.ok(&["limits", "on", "--api-url", &url]);
    home.write(&mine());
    let out = home.ok(&["uninstall"]);
    assert!(
        out.contains(&format!("limits off --api-url {url}")),
        "{out}"
    );
    assert_eq!(home.settings(), mine());
}

#[test]
fn on_needs_the_key_the_sender_will_read() {
    let (url, rx) = api(|| {});
    let home = Home::new("key", &mine());
    let on = |home: &Home| {
        let mut c = home.command(BIN, &["limits", "on", "--api-url", &url]);
        c.env("TOKENMOTH_API_KEY", "tm_other").output().unwrap()
    };
    assert!(!on(&home).status.success(), "another key is saved");
    assert_eq!(home.settings(), mine());
    std::fs::remove_file(home.0.join(".tokenmoth/credentials")).unwrap();
    let unsaved = home.0.join(".tokenmoth/credentials");
    let mut down = home.command(BIN, &["limits", "on", "--api-url", "http://127.0.0.1:1"]);
    assert!(!down
        .env("TOKENMOTH_API_KEY", "tm_typo")
        .output()
        .unwrap()
        .status
        .success());
    assert!(!unsaved.exists(), "a key no server accepted is not saved");
    assert!(on(&home).status.success());
    next(&rx);
    let saved = std::fs::read_to_string(home.0.join(".tokenmoth/credentials")).unwrap();
    assert_eq!(saved.trim(), "tm_other");
}

#[test]
fn setup_for_another_server_moves_the_readings_along() {
    // `--local` writes the hooks elsewhere, but the key and the status line are global.
    for local in [false, true] {
        let (old, old_rx) = api(|| {});
        let (new, new_rx) = api(|| {});
        let home = Home::new("setup", &mine());
        home.ok(&["limits", "on", "--api-url", &old]);
        next(&old_rx);
        let mut args = vec!["setup", "--key", "tm_new", "--api-url", &new];
        if local {
            args.push("--local");
        }
        let mut setup = home.command(BIN, &args);
        let out = setup.current_dir(&home.0).output().unwrap();
        assert!(out.status.success(), "{out:?}");
        let out = String::from_utf8_lossy(&out.stdout).into_owned();
        assert!(out.contains(&format!("limits on --api-url {new}")), "{out}");
        assert_eq!(home.status_line(8.0), "it's mine\n");
        assert!(next(&new_rx).starts_with("POST /v1/limits {"));
        assert!(
            old_rx.try_recv().is_err(),
            "the new key never goes to the old server"
        );
    }
}

#[test]
fn setup_moves_the_server_even_if_the_status_line_cannot_move() {
    let (old, _old_rx) = api(|| {});
    let home = Home::new("stuck", &mine());
    home.ok(&["limits", "on", "--api-url", &old]);
    let mut settings = home.settings();
    settings["statusLine"]["type"] = json!("other");
    home.write(&settings);
    let out = home.ok(&["setup", "--key", "tm_new", "--api-url", "http://new.test"]);
    assert!(out.contains("hooks installed"), "{out}");
    let state = std::fs::read_to_string(home.state()).unwrap();
    assert!(state.contains("http://new.test"), "{state}");
}
