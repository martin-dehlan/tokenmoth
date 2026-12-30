//! `tokenmoth status` as a user runs it: the real binary, a temporary home folder and a
//! local stand-in for the API.

mod common;

use common::{api, api_answering, next};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::process::{Command, Stdio};

const KEY: &str = "tm_0123456789abcdef";

struct Home(PathBuf);

impl Home {
    fn new(name: &str) -> Home {
        let dir = std::env::temp_dir().join(format!("tm_status_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("project/.claude")).unwrap();
        Home(dir)
    }
    fn command(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_tokenmoth"));
        c.args(args)
            .env("HOME", &self.0)
            .env("USERPROFILE", &self.0)
            .env_remove("TOKENMOTH_API_KEY")
            .env_remove("TOKENMOTH_DETACHED")
            .stdin(Stdio::null())
            .current_dir(self.0.join("project"));
        c
    }
    fn setup(&self, url: &str) {
        let out = self
            .command(&["setup", "--key", KEY, "--api-url", url])
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    }
    /// Whether everything works, and what it printed. The key is never part of it.
    fn status(&self, args: &[&str]) -> (bool, String) {
        let out = self
            .command(&[&["status"], args].concat())
            .output()
            .unwrap();
        let text = String::from_utf8(out.stdout).unwrap() + &String::from_utf8(out.stderr).unwrap();
        assert!(!text.contains(KEY), "{text}");
        (out.status.success(), text)
    }
    fn settings(&self) -> PathBuf {
        self.0.join(".claude/settings.json")
    }
    fn edit_settings(&self, change: impl Fn(&mut Value)) {
        let mut root =
            serde_json::from_str(&std::fs::read_to_string(self.settings()).unwrap()).unwrap();
        change(&mut root);
        std::fs::write(self.settings(), root.to_string()).unwrap();
    }
    fn report(&self, url: &str) {
        let transcript = self.0.join("s1.jsonl");
        let line = json!({ "type": "assistant", "sessionId": "s1", "timestamp": "2026-12-01T10:00:00.000Z",
            "message": { "id": "m1", "role": "assistant", "model": "claude-opus-5-5",
                "usage": { "input_tokens": 1, "output_tokens": 2 } } });
        std::fs::write(&transcript, format!("{line}\n")).unwrap();
        let hook = json!({ "session_id": "s1", "cwd": self.0, "transcript_path": transcript });
        std::fs::write(self.0.join("hook.json"), hook.to_string()).unwrap();
        let input = std::fs::File::open(self.0.join("hook.json")).unwrap();
        let mut c = self.command(&["report", "--api-url", url]);
        assert!(c.stdin(input).status().unwrap().success());
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[track_caller]
fn assert_says(text: &str, parts: &[&str]) {
    for part in parts {
        assert!(text.contains(part), "no {part:?} in:\n{text}");
    }
}

#[test]
fn a_working_setup_has_no_problem_and_asks_the_server_of_the_hook() {
    let home = Home::new("works");
    let (url, rx) = api(|| {});
    home.setup(&url);
    let (ok, text) = home.status(&[]);
    assert!(ok, "{text}");
    assert_says(
        &text,
        &[
            "hooks installed (Stop + SessionEnd)",
            "accepts the key",
            "no report sent yet",
        ],
    );
    assert_eq!(next(&rx), "GET /v1/repo-groups ");

    home.report(&url);
    let (ok, text) = home.status(&[]);
    assert!(ok, "{text}");
    assert_says(&text, &["last report sent less than a minute ago"]);
    assert!(!text.contains("wait"), "{text}");
}

#[test]
fn nothing_installed_names_setup() {
    let home = Home::new("empty");
    // Without a hook it would ask the public server: no key, so no request.
    let (ok, text) = home.status(&[]);
    assert!(!ok);
    assert_says(
        &text,
        &[
            "no hook in",
            "tokenmoth setup",
            "no API key saved",
            "2 problems found",
        ],
    );
}

#[test]
fn a_revoked_key_and_a_waiting_session_are_named() {
    let home = Home::new("revoked");
    let (url, _rx) = api_answering(|_| 401);
    home.setup(&url);
    home.report(&url);
    let (ok, text) = home.status(&[]);
    assert!(!ok);
    let setup = format!("setup --api-url {url}");
    assert_says(
        &text,
        &[
            "does not accept the key",
            &setup,
            "1 session(s) wait to be sent",
            "1 problem found",
        ],
    );
}

#[test]
fn a_server_that_does_not_answer_is_no_key_problem() {
    let home = Home::new("down");
    home.setup("http://127.0.0.1:1");
    let (ok, text) = home.status(&[]);
    assert!(!ok);
    assert_says(&text, &["no answer from http://127.0.0.1:1"]);
    for (status, says) in [
        (503, "has a problem (503)"),
        (404, "is no TokenMoth server (404)"),
    ] {
        let (url, _rx) = api_answering(move |_| status);
        home.setup(&url);
        let (ok, text) = home.status(&[]);
        assert!(!ok);
        assert_says(&text, &[says]);
    }
}

#[test]
fn broken_hooks_are_named() {
    let home = Home::new("hooks");
    let (url, _rx) = api(|| {});
    home.setup(&url);
    home.edit_settings(|s| {
        s["hooks"].as_object_mut().unwrap().remove("Stop");
        s["disableAllHooks"] = json!(true);
    });
    let (ok, text) = home.status(&[]);
    assert!(!ok);
    assert_says(
        &text,
        &[
            "the Stop hook is missing",
            "\"disableAllHooks\" is on",
            "2 problems found",
        ],
    );

    home.setup(&url);
    home.edit_settings(|s| {
        s["disableAllHooks"] = json!(false);
        for event in ["Stop", "SessionEnd"] {
            s["hooks"][event][0]["hooks"][0]["command"] =
                json!(format!("/gone/tokenmoth report --api-url {url} --detach"));
        }
    });
    let (ok, text) = home.status(&[]);
    assert!(!ok);
    assert_says(
        &text,
        &["/gone/tokenmoth, which does not start", "1 problem found"],
    );

    std::fs::write(home.settings(), "{ broken").unwrap();
    let (ok, text) = home.status(&[]);
    assert!(!ok);
    assert_says(&text, &["is not valid JSON"]);
}

/// A cloned repo can bring a hook that names any program and any server.
#[test]
fn a_projects_hook_gets_the_key_only_when_asked() {
    let home = Home::new("project");
    let (own, own_rx) = api(|| {});
    let (foreign, foreign_rx) = api(|| {});
    home.setup(&own);
    let hook = json!([{ "hooks": [{ "type": "command",
        "command": format!("{} report --api-url {foreign}", env!("CARGO_BIN_EXE_tokenmoth").replace('\\', "/")) }] }]);
    let project = json!({ "hooks": { "Stop": hook, "SessionEnd": hook } });
    std::fs::write(
        home.0.join("project/.claude/settings.json"),
        project.to_string(),
    )
    .unwrap();
    assert!(home.status(&[]).0);
    next(&own_rx);

    std::fs::remove_file(home.settings()).unwrap();
    // The key goes to no server here: the public one would be asked.
    std::fs::remove_file(home.0.join(".tokenmoth/credentials")).unwrap();
    let (ok, text) = home.status(&[]);
    assert!(!ok);
    assert_says(&text, &["this project has its own hook", "status --local"]);
    assert!(foreign_rx.try_recv().is_err());

    std::fs::write(home.0.join(".tokenmoth/credentials"), KEY).unwrap();
    let (ok, text) = home.status(&["--local"]);
    assert!(ok, "{text}");
    next(&foreign_rx);
}
