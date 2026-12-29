//! What this machine reported, one small file per session in `~/.tokenmoth/sessions` (#396,
//! #397).
//!
//! Claude Code writes the transcript asynchronously, so a hook can run before the last
//! response of the turn is in the file. Each report notes how much of the transcript it
//! saw; when the file has grown since, the session is sent again. A report that did not
//! get through saw nothing (size 0). The API replaces a session's row, so nothing is
//! counted twice.
//!
//! PRIVACY: the files hold local paths and stay on this machine.

use crate::{atomic_write, live_transcripts, subagent_files, user_home};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// How long the detached report waits for lines written after the hook ran.
pub const SETTLE: Duration = Duration::from_secs(2);
/// A transcript written to more recently belongs to a running session, whose own hooks
/// report it.
const QUIET: Duration = Duration::from_secs(2 * 60);
/// A session without a new line for this long is over.
const KEEP: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Serialize, Deserialize, Debug, PartialEq, Clone)]
pub struct Reported {
    pub api_url: String,
    /// `account` of the key it was sent with.
    pub account: String,
    pub transcript: PathBuf,
    pub cwd: String,
    /// `size` of the transcript files when they were read for the report. 0 until the API
    /// has stored one.
    pub size: u64,
}

impl Reported {
    pub fn grew(&self, session_id: &str) -> bool {
        // A smaller transcript lost lines, and sending it would lower a good total.
        size(session_id, &self.transcript) > self.size
    }
}

/// Tells API keys apart without storing one: the start of the key's SHA-256.
pub fn account(key: &str) -> String {
    Sha256::digest(key.as_bytes()).iter().take(8).map(|b| format!("{b:02x}")).collect()
}

/// Bytes in all files the report reads. Transcripts are only ever appended to.
pub fn size(session_id: &str, transcript: &Path) -> u64 {
    let files = live_transcripts(session_id, transcript);
    let subagents = files.iter().flat_map(|t| subagent_files(session_id, t));
    files
        .iter()
        .cloned()
        .chain(subagents)
        .filter_map(|p| Some(p.metadata().ok()?.len()))
        .sum()
}

pub fn dir() -> Option<PathBuf> {
    Some(user_home()?.join(".tokenmoth").join("sessions"))
}

/// None for an id that is no safe file name; Claude Code's are UUIDs.
fn file(dir: &Path, session_id: &str) -> Option<PathBuf> {
    let safe = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    (!session_id.is_empty() && session_id.chars().all(safe))
        .then(|| dir.join(format!("{session_id}.json")))
}

pub fn read(dir: &Path, session_id: &str) -> Option<Reported> {
    serde_json::from_str(&std::fs::read_to_string(file(dir, session_id)?).ok()?).ok()
}

/// Best effort: without the note no later report looks at the session.
pub fn write(dir: &Path, session_id: &str, reported: &Reported) {
    if let (Some(path), Ok(text)) = (file(dir, session_id), serde_json::to_string(reported)) {
        let _ = atomic_write(&path, &text, Some(0o600));
    }
}

pub fn forget(dir: &Path, session_id: &str) {
    if let Some(path) = file(dir, session_id) {
        let _ = std::fs::remove_file(path);
    }
}

/// Sessions of this server and account that ended with lines the API does not have.
pub fn incomplete(dir: &Path, api_url: &str, account: &str, own: &str) -> Vec<(String, Reported)> {
    let mut found = unfinished(dir, own);
    found.retain(|(_, r)| r.api_url == api_url && r.account == account);
    found
}

/// How many sessions of this server wait for a key other than `key`.
pub fn waiting_for_another_key(dir: &Path, api_url: &str, key: &str) -> usize {
    let account = account(key);
    unfinished(dir, "").iter().filter(|(_, r)| r.api_url == api_url && r.account != account).count()
}

/// `backfill` sent the session with `key`, so it no longer waits for another one.
pub fn forget_another_key(dir: &Path, session_id: &str, api_url: &str, key: &str) {
    if read(dir, session_id).is_some_and(|r| r.api_url == api_url && r.account != account(key)) {
        forget(dir, session_id);
    }
}

/// Every session that ended with lines the API does not have. Drops the notes of sessions
/// that are over or whose transcript is gone.
fn unfinished(dir: &Path, own: &str) -> Vec<(String, Reported)> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let Some(id) = name.to_str().and_then(|n| n.strip_suffix(".json")) else {
            continue;
        };
        if id == own {
            continue;
        }
        let Some(reported) = read(dir, id) else {
            continue;
        };
        let Ok(written) = reported.transcript.metadata().and_then(|m| m.modified()) else {
            forget(dir, id);
            continue;
        };
        let quiet = SystemTime::now()
            .duration_since(written)
            .unwrap_or_default();
        if quiet < QUIET {
            continue;
        }
        if reported.grew(id) {
            found.push((id.to_string(), reported));
        } else if quiet > KEEP {
            forget(dir, id);
        }
    }
    found
}
