//! `tokenmoth status` as a user runs it: the real binary, a temporary home folder and a
//! local stand-in for the API.

mod common;

use common::{api, api_answering, next};
use serde_json::{json, Value};
use std::io::{Read, Write};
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
            .env_remove("CLAUDE_CONFIG_DIR")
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
        (404, "is no TokenMoth server"),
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
    let bin = env!("CARGO_BIN_EXE_tokenmoth").replace('\\', "/");
    let hook = json!([{ "hooks": [{ "type": "command", "command": format!("{bin} report --api-url {foreign}") }] }]);
    let project = json!({ "hooks": { "Stop": hook, "SessionEnd": hook } });
    std::fs::write(
        home.0.join("project/.claude/settings.json"),
        project.to_string(),
    )
    .unwrap();
    assert!(home.status(&[]).0);
    next(&own_rx);

    std::fs::remove_file(home.settings()).unwrap();
    let (ok, text) = home.status(&[]);
    assert!(!ok);
    let runs = format!("It runs {bin} and reports to {foreign}");
    assert_says(
        &text,
        &[
            "no hook in",
            &runs,
            "status --local",
            "key and server not checked",
        ],
    );
    assert!(foreign_rx.try_recv().is_err());

    let (ok, text) = home.status(&["--local"]);
    assert!(ok, "{text}");
    next(&foreign_rx);
}

/// The saved key may belong to a self-hosted server, so it must not go to the public one.
#[test]
fn without_a_readable_hook_the_key_goes_nowhere() {
    let home = Home::new("nowhere");
    let (url, rx) = api(|| {});
    home.setup(&url);
    // Any request would go through this proxy.
    let (proxy, proxy_rx) = api(|| {});
    for settings in ["{ broken", "{}"] {
        std::fs::write(home.settings(), settings).unwrap();
        let mut c = home.command(&["status"]);
        let out = c
            .env("HTTPS_PROXY", &proxy)
            .env("HTTP_PROXY", &proxy)
            .output()
            .unwrap();
        assert!(!out.status.success());
        assert_says(
            &String::from_utf8(out.stdout).unwrap(),
            &["key and server not checked"],
        );
    }
    assert!(rx.try_recv().is_err());
    assert!(proxy_rx.try_recv().is_err());
}

/// The dashboard and other sites answer every path, if only with a page.
#[test]
fn a_web_page_does_not_accept_the_key() {
    let home = Home::new("page");
    let html = "HTTP/1.1 200 OK\r\ncontent-length: 6\r\nconnection: close\r\n\r\n<html>";
    let login =
        "HTTP/1.1 307 Found\r\nlocation: /login\r\ncontent-length: 0\r\nconnection: close\r\n\r\n";
    for answer in [html, login] {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let _ = stream.read(&mut [0; 4096]);
                let _ = stream.write_all(answer.as_bytes());
            }
        });
        home.setup(&url);
        let (ok, text) = home.status(&[]);
        assert!(!ok);
        assert_says(&text, &["is no TokenMoth server"]);
    }
    home.setup("localhost:8080");
    assert_says(
        &home.status(&[]).1,
        &["localhost:8080 is no TokenMoth server"],
    );
}

#[test]
fn a_rejected_key_from_the_environment_names_the_variable() {
    let home = Home::new("env");
    let (url, _rx) = api_answering(|_| 401);
    home.setup(&url);
    let out = home
        .command(&["status"])
        .env("TOKENMOTH_API_KEY", KEY)
        .output()
        .unwrap();
    assert_says(
        &String::from_utf8(out.stdout).unwrap(),
        &["change or remove TOKENMOTH_API_KEY"],
    );
}

#[test]
fn the_settings_claude_code_reads_are_checked() {
    let home = Home::new("elsewhere");
    let (url, _rx) = api(|| {});
    home.setup(&url);
    let run = || {
        let out = home
            .command(&["status"])
            .env("CLAUDE_CONFIG_DIR", home.0.join("other"))
            .output()
            .unwrap();
        (out.status.success(), String::from_utf8(out.stdout).unwrap())
    };
    let (ok, text) = run();
    assert!(!ok);
    assert_says(&text, &["CLAUDE_CONFIG_DIR is set"]);
    std::fs::create_dir_all(home.0.join("other")).unwrap();
    std::fs::copy(home.settings(), home.0.join("other/settings.json")).unwrap();
    let (ok, text) = run();
    assert!(ok, "{text}");

    let project = home.0.join("project/.claude/settings.local.json");
    std::fs::write(project, r#"{ "disableAllHooks": true }"#).unwrap();
    assert_says(
        &home.status(&[]).1,
        &["runs no hooks here", "settings.local.json"],
    );
}

#[test]
fn hooks_with_their_own_key_or_no_program_are_a_problem() {
    let home = Home::new("oldform");
    let (url, _rx) = api(|| {});
    for (command, says) in [
        (
            format!(
                "{} report --key {KEY} --api-url {url}",
                env!("CARGO_BIN_EXE_tokenmoth")
            ),
            "an API key of their own",
        ),
        (
            format!("tokenmoth report --api-url {url}"),
            "tokenmoth, which does not start",
        ),
    ] {
        home.setup(&url);
        home.edit_settings(|s| {
            for event in ["Stop", "SessionEnd"] {
                s["hooks"][event][0]["hooks"][0]["command"] = json!(command);
            }
        });
        let out = home
            .command(&["status"])
            .env("PATH", home.0.join("empty"))
            .output()
            .unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(!out.status.success() && !text.contains(KEY), "{text}");
        assert_says(&text, &[says]);
    }
}
