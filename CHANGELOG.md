# Changelog

Changes to the `tokenmoth` command line tool, in the style of
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/). Versions before 0.3.0 are described in
their [GitHub releases](https://github.com/martin-dehlan/tokenmoth/releases).

## [0.3.0] — 2026-12-30

A report that fails is sent again later, and a new command says whether tracking works.

To update, run `npx -y tokenmoth@latest setup`. If you installed `tokenmoth` itself, update it the same
way you installed it, then run `tokenmoth setup`.

Reports that failed before this update are not found by themselves. To send them, run
`npx -y tokenmoth@latest backfill` once. It sends the sessions still on this machine; those that
already arrived are not counted twice.

**With your own server**, add `--api-url <server>` to both `setup` and `backfill`. Without it, they use
`https://api.tokenmoth.com`.

### Added

- `npx -y tokenmoth@latest status` (or `tokenmoth status`, if installed) checks the hooks, your API
  key and the server. It shows when the last report was sent and how many sessions still wait, and
  names the fix for each problem (#398).

### Changed

- To send reports again later, the tool keeps a small note per session in `~/.tokenmoth/sessions`. It
  holds local file paths, the server and a short hash of your API key. A later report
  deletes it once the session is fully sent and a day old. A session that cannot be sent keeps its note until its transcript is gone.
- `~/.tokenmoth/last-report.json` holds the time of the last report, the server and the same
  hash, for `status`.
- These files stay on your machine, and `tokenmoth uninstall` deletes them (#396, #397, #398).

### Fixed

- The last response of a turn could be missing from a report, because Claude Code had not written it
  to the transcript yet. The tool now looks a second time (#396).
- A report that fails, for example without a connection, is sent again by a later session. Before,
  it was lost. After a change of the API key, `setup` counts the sessions that still wait and names
  the `backfill` command that sends them with the new key (#397).
- On Windows, the report in the background no longer keeps the output of the hook open, so nothing
  waits for it (#396).

### Security

- None.
