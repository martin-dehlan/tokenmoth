# Changelog

Changes to the `tokenmoth` command line tool, in the style of
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/). Versions before 0.3.0 are described in
their [GitHub releases](https://github.com/martin-dehlan/tokenmoth/releases).

## [0.3.0] — 2026-12-30

Sessions no longer go missing without a word, and a new command says whether tracking works.

To update, run `npx -y tokenmoth@latest setup`. With your own server, add `--api-url <server>`.

### Added

- `tokenmoth status` checks the hooks, your API key and the server. It shows when the last report
  was sent and how many sessions still wait, and names the fix for each problem (#398).

### Changed

- To send reports again later, the tool keeps a small note per session in `~/.tokenmoth/sessions`
  for up to a day. The note holds file paths and stays on your machine. `tokenmoth uninstall`
  deletes it (#396, #397).

### Fixed

- The last response of a turn could be missing from a report, because Claude Code had not written it
  to the transcript yet. The tool now looks a second time (#396).
- A report that fails, for example without a connection, is sent again by a later session. Before,
  it was lost (#397).

### Security

- None.
