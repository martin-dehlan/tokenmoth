# tokenmoth

Track, aggregate and visualize **Claude Code** token usage & cost — per Git repo.
This is a thin npm wrapper around the prebuilt `tokenmoth` Rust binary: no Rust
toolchain, no compile. Its `postinstall` downloads the right binary for your
platform from the public distribution host.

```bash
# one-off, no install
npx -y tokenmoth@latest setup --api-url https://api.tokenmoth.com   # asks for your key

# or install globally
npm install -g tokenmoth
tokenmoth setup --api-url https://api.tokenmoth.com   # paste your key when asked
```

Other install paths (curl / PowerShell / Homebrew) and full docs:
<https://github.com/martin-dehlan/tokenmoth#install>

### Is it working?

```bash
npx -y tokenmoth@latest status   # or: tokenmoth status
```

Checks the hooks, your API key, the server and the version the hooks run, shows the last
report and sessions that still wait to be sent, and names the fix for each problem. It
sends no usage and exits with 1 when something is wrong. Use `--local` for hooks installed
with `setup --local`.

### Import past sessions (backfill)

Already used Claude Code before installing? Pull your history in (idempotent —
safe to re-run, and totals add up across machines without double-counting):

```bash
tokenmoth backfill --api-url https://api.tokenmoth.com
# --repo <name> to import a single repo · --dry-run to preview · --since <date>
```

Versions up to 0.1.9 counted some responses more than once and left subagents out.
Update the hooks first, then import once more (Enter keeps your saved key):

```bash
npx -y tokenmoth@latest setup --api-url https://api.tokenmoth.com
npx -y tokenmoth@latest backfill --api-url https://api.tokenmoth.com
```

This reads your whole history again and replaces each session. Sessions whose transcript is gone stay marked as an old
estimate in the dashboard.

### Claude Desktop (MCP server)

Track **Claude Desktop** sessions too by adding tokenmoth as an MCP server in
`claude_desktop_config.json`. It exposes a `report_session` tool that forwards
usage to the same endpoint, tagged `source=desktop_mcp` (Desktop sessions show a
`desktop` badge in the dashboard; Claude Code hook sessions are unaffected):

```jsonc
{
  "mcpServers": {
    "tokenmoth": {
      "command": "tokenmoth",
      "args": ["mcp", "--key", "<your-key>", "--api-url", "https://api.tokenmoth.com"]
    }
  }
}
```

### How it picks a binary

`postinstall` maps `process.platform`/`process.arch` to a Rust target triple and
fetches `tokenmoth-<target>.tar.gz` (+ `.sha256`) from the GitHub Release matching
the package version (`cli-v<version>`), falling back to the latest release. Supported:
macOS (arm64/x64), Linux (arm64/x64), Windows (x64).

Env overrides: `TOKENMOTH_DIST_BASE` (download base serving `<base>/<artifact>`, e.g. a mirror), `TOKENMOTH_SKIP_DOWNLOAD=1`
(skip the fetch, e.g. in CI). Extraction uses the system `tar`, which every supported
platform ships (Windows since version 10).
