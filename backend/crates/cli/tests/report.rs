//! `tokenmoth report` as Claude Code's hooks run it: the real binary, a temporary home
//! folder and a local stand-in for the API. All numbers are made up.

mod common;

use common::{api, next};
use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::Receiver;
use std::time::{Duration, SystemTime};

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
    /// The hook's process. `detached` is the background half that the hook leaves behind.
    fn report(&self, session: &str, url: &str, detached: bool) {
        let mut c = Command::new(env!("CARGO_BIN_EXE_tokenmoth"));
        c.args(["report", "--api-url", url])
            .env("HOME", &self.0)
            .env("USERPROFILE", &self.0)
            .env("TOKENMOTH_API_KEY", "tm_test")
            .env_remove("TOKENMOTH_DETACHED")
            .stdin(Stdio::piped());
        if detached {
            c.env("TOKENMOTH_DETACHED", "1");
        }
        let hook = json!({ "session_id": session, "cwd": self.0.join("app"),
            "transcript_path": self.transcript(session) });
        let mut child = c.spawn().unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(hook.to_string().as_bytes())
            .unwrap();
        assert!(child.wait().unwrap().success());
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
    // The line arrives while the first report is on its way. It is the same line after
    // the second one, which must not matter.
    let (url, rx) = api(move || {
        if std::fs::read_to_string(&late).unwrap().lines().count() == 1 {
            respond(&late, "m2", 5);
        }
    });
    home.report("a", &url, true);
    assert_eq!(sent(&rx), ("a".into(), 10, None));
    assert_eq!(sent(&rx), ("a".into(), 15, None));
    home.report("a", &url, true);
    assert_eq!(sent(&rx), ("a".into(), 15, None));
    assert!(rx.try_recv().is_err(), "a complete session is sent once");
}

#[test]
fn the_next_session_completes_one_that_ended_without_a_report() {
    let home = Home::new("next");
    let (url, rx) = api(|| {});
    let (a, b) = (home.transcript("a"), home.transcript("b"));
    respond(&a, "m1", 10);
    respond(&b, "m1", 1);
    home.report("a", &url, false);
    assert_eq!(sent(&rx), ("a".into(), 10, None));

    // Still being written to: its own hooks report it.
    respond(&a, "m2", 5);
    home.report("b", &url, false);
    assert_eq!(sent(&rx).0, "b");
    assert!(rx.try_recv().is_err());

    last_written(&a, MINUTES);
    let (other, other_rx) = api(|| {});
    home.report("b", &other, false);
    assert_eq!(sent(&other_rx).0, "b");
    assert!(
        other_rx.try_recv().is_err(),
        "a goes only to the server it was reported to"
    );

    home.report("b", &url, false);
    assert_eq!(sent(&rx).0, "b");
    let ended = Some("2026-12-01T10:00:00.000Z".to_string());
    assert_eq!(sent(&rx), ("a".into(), 15, ended));

    home.report("b", &url, false);
    assert_eq!(sent(&rx).0, "b");
    assert!(rx.try_recv().is_err(), "nothing new in a");
}

#[test]
fn notes_of_finished_sessions_are_removed() {
    let home = Home::new("notes");
    let (url, _rx) = api(|| {});
    for session in ["old", "gone", "b"] {
        respond(&home.transcript(session), "m1", 1);
        home.report(session, &url, false);
        assert!(home.note(session).is_file());
    }
    last_written(&home.transcript("old"), Duration::from_secs(48 * 60 * 60));
    std::fs::remove_file(home.transcript("gone")).unwrap();
    home.report("b", &url, false);
    assert!(!home.note("old").exists());
    assert!(!home.note("gone").exists());
    assert!(home.note("b").exists());
}
