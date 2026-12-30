//! `tokenmoth report` as Claude Code's hooks run it: the real binary, a temporary home
//! folder and a local stand-in for the API. All numbers are made up.

mod common;

use common::{api, api_answering, next};
use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

struct Home(PathBuf);

impl Home {
    fn new(name: &str) -> Home {
        let dir = std::env::temp_dir().join(format!("tm_report_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("app")).unwrap();
        Home(dir)
    }
    fn transcript(&self, session: &str) -> PathBuf {
        self.0.join(format!("{session}.jsonl"))
    }
    fn note(&self, session: &str) -> PathBuf {
        self.0.join(format!(".tokenmoth/sessions/{session}.json"))
    }
    fn hook(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_tokenmoth"));
        c.arg("report")
            .args(args)
            .env("HOME", &self.0)
            .env("USERPROFILE", &self.0)
            .env_remove("CLAUDE_CONFIG_DIR")
            .env("TOKENMOTH_API_KEY", "tm_test")
            .env_remove("TOKENMOTH_DETACHED")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        c
    }
    /// Runs it with the hook's input until it exits and its output is closed.
    fn run(&self, session: &str, mut c: Command) {
        let hook = json!({ "session_id": session, "cwd": self.0.join("app"),
            "transcript_path": self.transcript(session) });
        let mut child = c.spawn().unwrap();
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(hook.to_string().as_bytes()).unwrap();
        drop(stdin);
        assert!(child.wait_with_output().unwrap().status.success());
    }
    /// A report Claude Code waits for.
    fn foreground(&self, session: &str, url: &str) {
        self.run(session, self.hook(&["--api-url", url]));
    }
    /// The background half that the installed hook leaves behind.
    fn background(&self, session: &str, url: &str) {
        self.background_as(session, url, "tm_test");
    }
    fn background_as(&self, session: &str, url: &str, key: &str) {
        let mut c = self.hook(&["--api-url", url]);
        c.env("TOKENMOTH_DETACHED", "1")
            .env("TOKENMOTH_API_KEY", key);
        self.run(session, c);
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Claude Code writes one response of `output` tokens.
fn respond(transcript: &Path, id: &str, output: i64) {
    let session = transcript.file_stem().unwrap().to_str().unwrap();
    let line = json!({ "type": "assistant", "sessionId": session, "uuid": id,
        "timestamp": "2026-12-01T10:00:00.000Z",
        "message": { "id": id, "role": "assistant", "model": "claude-opus-5-5",
            "usage": { "input_tokens": 1, "output_tokens": output } } });
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(transcript)
        .unwrap();
    writeln!(f, "{line}").unwrap();
}

fn last_written(path: &Path, ago: Duration) {
    let f = std::fs::File::options().write(true).open(path).unwrap();
    f.set_modified(SystemTime::now() - ago).unwrap();
}

/// Session, output tokens and end time of the next request.
fn sent(rx: &Receiver<String>) -> (String, i64, Option<String>) {
    let request = next(rx);
    let body: Value =
        serde_json::from_str(request.strip_prefix("POST /v1/telemetry ").unwrap()).unwrap();
    let text = |k: &str| body[k].as_str().map(str::to_string);
    (
        text("session_id").unwrap(),
        body["output_tokens"].as_i64().unwrap(),
        text("ended_at"),
    )
}

const MINUTES: Duration = Duration::from_secs(10 * 60);

#[test]
fn a_response_written_after_the_hook_ran_is_reported() {
    let home = Home::new("late");
    let transcript = home.transcript("a");
    respond(&transcript, "m1", 10);
    let late = transcript.clone();
    // The line arrives while the first report is on its way.
    let (url, rx) = api(move || {
        if std::fs::read_to_string(&late).unwrap().lines().count() == 1 {
            respond(&late, "m2", 5);
        }
    });
    home.background("a", &url);
    assert_eq!(sent(&rx), ("a".into(), 10, None));
    assert_eq!(sent(&rx), ("a".into(), 15, None));
    home.background("a", &url);
    assert_eq!(sent(&rx), ("a".into(), 15, None));
    assert!(rx.try_recv().is_err(), "a complete session is sent once");
}

#[test]
fn a_transcript_that_appears_after_the_hook_ran_is_reported() {
    let home = Home::new("appears");
    let (url, rx) = api(|| {});
    let transcript = home.transcript("a");
    let writer = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(700));
        respond(&transcript, "m1", 10);
    });
    home.background("a", &url);
    writer.join().unwrap();
    assert_eq!(sent(&rx), ("a".into(), 10, None));
    assert!(rx.try_recv().is_err());
}

/// Whoever runs the hook may read its output to the end, so nothing left in the
/// background may hold it open.
#[test]
fn the_installed_hook_does_not_wait_for_the_background_report() {
    let home = Home::new("detach");
    let (url, rx) = api(|| std::thread::sleep(Duration::from_secs(3)));
    respond(&home.transcript("a"), "m1", 10);
    let start = Instant::now();
    home.run("a", home.hook(&["--detach", "--api-url", &url]));
    let took = start.elapsed();
    assert!(took < Duration::from_millis(2500), "{took:?}");
    assert_eq!(sent(&rx), ("a".into(), 10, None));
    // Its last write, so that it does not outlive the test.
    let stored =
        || std::fs::read_to_string(home.note("a")).is_ok_and(|n| !n.contains("\"size\":0"));
    while !stored() && start.elapsed() < Duration::from_secs(20) {
        std::thread::sleep(Duration::from_millis(50));
    }
    std::thread::sleep(Duration::from_millis(2500));
}

#[test]
fn a_later_session_completes_one_that_ended_without_a_report() {
    let home = Home::new("next");
    let (url, rx) = api(|| {});
    let (a, b) = (home.transcript("a"), home.transcript("b"));
    respond(&a, "m1", 10);
    respond(&b, "m1", 1);
    home.foreground("a", &url);
    assert_eq!(sent(&rx), ("a".into(), 10, None));
    let only_b = |why: &str| {
        assert_eq!(sent(&rx).0, "b");
        assert!(rx.try_recv().is_err(), "{why}");
    };

    respond(&a, "m2", 5);
    home.background("b", &url);
    only_b("still being written to: its own hooks report it");

    last_written(&a, MINUTES);
    home.foreground("b", &url);
    only_b("Claude Code waits for this report");
    home.background_as("b", &url, "tm_other_account");
    only_b("a belongs to another account");
    let (other, other_rx) = api(|| {});
    home.background("b", &other);
    assert_eq!(sent(&other_rx).0, "b");
    assert!(other_rx.try_recv().is_err(), "a belongs to another server");

    home.background("b", &url);
    assert_eq!(sent(&rx).0, "b");
    let ended = Some("2026-12-01T10:00:00.000Z".to_string());
    assert_eq!(sent(&rx), ("a".into(), 15, ended));
    home.background("b", &url);
    only_b("nothing new in a");
}

#[test]
fn a_transcript_that_lost_lines_does_not_lower_the_total() {
    let home = Home::new("shrunk");
    let (url, rx) = api(|| {});
    let a = home.transcript("a");
    respond(&a, "m1", 10);
    respond(&a, "m2", 500);
    respond(&home.transcript("b"), "m1", 1);
    home.foreground("a", &url);
    assert_eq!(sent(&rx).1, 510);
    std::fs::remove_file(&a).unwrap();
    respond(&a, "m1", 10);
    last_written(&a, MINUTES);
    home.background("b", &url);
    assert_eq!(sent(&rx).0, "b");
    assert!(rx.try_recv().is_err());
}

#[test]
fn notes_hold_no_key_and_go_when_the_session_is_over() {
    let home = Home::new("notes");
    let (url, _rx) = api(|| {});
    for session in ["old", "gone", "b"] {
        respond(&home.transcript(session), "m1", 1);
        home.foreground(session, &url);
        assert!(!std::fs::read_to_string(home.note(session))
            .unwrap()
            .contains("tm_test"));
    }
    last_written(&home.transcript("old"), Duration::from_secs(48 * 60 * 60));
    std::fs::remove_file(home.transcript("gone")).unwrap();
    home.background("b", &url);
    assert!(!home.note("old").exists());
    assert!(!home.note("gone").exists());
    assert!(home.note("b").exists());
}

#[test]
fn a_refused_session_is_dropped_and_a_failure_keeps_the_rest_for_later() {
    let home = Home::new("status");
    let (sessions, b) = (["a1", "a2"], home.transcript("b"));
    respond(&b, "m1", 1);
    for (status, requests, notes_left) in [
        (429, 1, 2),
        (500, 1, 2),
        (401, 1, 2),
        (404, 1, 2),
        (400, 2, 0),
    ] {
        let (url, rx) = api_answering(move |request| {
            let recovered = request.contains("\"session_id\":\"a") && request.contains("ended_at");
            if recovered {
                status
            } else {
                202
            }
        });
        for session in sessions {
            let _ = std::fs::remove_file(home.transcript(session));
            respond(&home.transcript(session), "m1", 10);
            home.foreground(session, &url);
            respond(&home.transcript(session), "m2", 5);
            last_written(&home.transcript(session), MINUTES);
            next(&rx);
        }
        home.background("b", &url);
        assert_eq!(sent(&rx).0, "b");
        assert_eq!(rx.try_iter().count(), requests, "{status}");
        let left = sessions.iter().filter(|s| home.note(s).exists()).count();
        assert_eq!(left, notes_left, "{status}");
    }
}

#[test]
fn uninstall_removes_the_notes_even_without_a_hook() {
    let home = Home::new("uninstall");
    let (url, _rx) = api(|| {});
    respond(&home.transcript("a"), "m1", 1);
    home.foreground("a", &url);
    let mut c = Command::new(env!("CARGO_BIN_EXE_tokenmoth"));
    c.arg("uninstall")
        .env("HOME", &home.0)
        .env("USERPROFILE", &home.0)
        .env_remove("CLAUDE_CONFIG_DIR");
    assert!(c.output().unwrap().status.success());
    assert!(!home.0.join(".tokenmoth/sessions").exists());
}

#[test]
fn a_session_that_ended_offline_is_sent_by_a_later_one() {
    let home = Home::new("offline");
    let a = home.transcript("a");
    respond(&a, "m1", 10);
    respond(&home.transcript("b"), "m1", 1);
    let down = Arc::new(AtomicBool::new(true));
    let is_down = down.clone();
    let (url, rx) = api_answering(move |_| if is_down.load(SeqCst) { 503 } else { 202 });
    for run in 1..=2 {
        home.background("a", &url);
        assert_eq!(sent(&rx), ("a".into(), 10, None));
        assert!(
            rx.try_recv().is_err(),
            "run {run}: one request, no retry loop"
        );
    }
    last_written(&a, MINUTES);
    home.background("b", &url);
    assert_eq!(sent(&rx).0, "b");
    assert!(rx.try_recv().is_err(), "b failed, so a waits");

    down.store(false, SeqCst);
    home.background("b", &url);
    assert_eq!(sent(&rx).0, "b");
    let ended = Some("2026-12-01T10:00:00.000Z".to_string());
    assert_eq!(sent(&rx), ("a".into(), 10, ended));
    home.background("b", &url);
    assert_eq!(sent(&rx).0, "b");
    assert!(rx.try_recv().is_err(), "a was sent once");
}

/// The computer can go off in the middle of a request.
#[test]
fn a_session_is_noted_before_its_first_request() {
    let home = Home::new("before");
    respond(&home.transcript("a"), "m1", 10);
    let note = home.note("a");
    let (url, rx) = api_answering(move |_| if note.exists() { 202 } else { 500 });
    home.foreground("a", &url);
    next(&rx);
    let note: Value =
        serde_json::from_str(&std::fs::read_to_string(home.note("a")).unwrap()).unwrap();
    assert_ne!(
        note["size"], 0,
        "stored, so the note existed during the request"
    );
}

#[test]
fn a_summary_the_api_refuses_leaves_no_note() {
    let home = Home::new("refused");
    respond(&home.transcript("a"), "m1", 10);
    let (url, _rx) = api_answering(|_| 400);
    home.foreground("a", &url);
    assert!(!home.note("a").exists());
}

#[test]
fn a_revoked_key_leaves_the_session_to_backfill_with_the_new_one() {
    let home = Home::new("revoked");
    let kept = home.0.join(".claude/projects/app/a.jsonl");
    std::fs::create_dir_all(kept.parent().unwrap()).unwrap();
    respond(&kept, "m1", 10);
    std::fs::copy(&kept, home.transcript("a")).unwrap();
    last_written(&home.transcript("a"), MINUTES);
    respond(&home.transcript("b"), "m1", 1);
    let revoked = Arc::new(AtomicBool::new(true));
    let is_revoked = revoked.clone();
    let (url, rx) = api_answering(move |_| if is_revoked.load(SeqCst) { 401 } else { 202 });
    home.foreground("a", &url);
    assert_eq!(sent(&rx).0, "a");
    revoked.store(false, SeqCst);
    // An earlier backfill whose cutoff is newer than the waiting session.
    std::fs::write(
        home.0.join(".tokenmoth/backfill-state.json"),
        json!({ format!("{url}#v2"): "2026-12-02T00:00:00.000Z" }).to_string(),
    )
    .unwrap();

    let cli = |args: &[&str]| {
        let mut c = Command::new(env!("CARGO_BIN_EXE_tokenmoth"));
        c.args(args)
            .args(["--api-url", &url])
            .env("HOME", &home.0)
            .env("USERPROFILE", &home.0)
            .env_remove("TOKENMOTH_API_KEY")
            .env_remove("CLAUDE_CONFIG_DIR");
        let out = c.output().unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    let out = cli(&["setup", "--key", "tm_test"]);
    assert!(!out.contains("another API key"), "the same key: {out}");
    let out = cli(&["setup", "--key", "tm_new"]);
    assert!(out.contains("1 session(s) are not fully sent"), "{out}");
    home.background_as("b", &url, "tm_new");
    assert_eq!(sent(&rx).0, "b");
    assert!(
        rx.try_recv().is_err(),
        "the new key can belong to another account"
    );

    cli(&["backfill", "--yes"]);
    assert_eq!(sent(&rx).0, "a");
    let state = std::fs::read_to_string(home.0.join(".tokenmoth/backfill-state.json")).unwrap();
    assert!(
        state.contains("2026-12-02"),
        "the cutoff does not go back: {state}"
    );
    assert!(!home.note("a").exists());
    let out = cli(&["setup", "--key", "tm_new"]);
    assert!(!out.contains("another API key"), "{out}");
}

/// A failed uninstall leaves the hook, which still needs its notes.
#[test]
fn a_failed_uninstall_keeps_the_notes() {
    let home = Home::new("broken");
    let (url, _rx) = api(|| {});
    respond(&home.transcript("a"), "m1", 1);
    home.foreground("a", &url);
    std::fs::create_dir_all(home.0.join(".claude")).unwrap();
    std::fs::write(home.0.join(".claude/settings.json"), "{ broken").unwrap();
    let mut c = Command::new(env!("CARGO_BIN_EXE_tokenmoth"));
    c.arg("uninstall")
        .env("HOME", &home.0)
        .env("USERPROFILE", &home.0);
    assert!(!c.output().unwrap().status.success());
    assert!(home.note("a").exists());
}
