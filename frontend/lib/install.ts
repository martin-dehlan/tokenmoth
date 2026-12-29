// Per-OS install commands + browser OS detection for the install blocks.
// macOS and Linux share the curl|sh path; Windows has a native PowerShell
// installer (irm|iex → tokenmoth.exe). WSL counts as Linux (detected as such).

export type Os = "macos" | "linux" | "windows";

export const OS_OPTIONS: { id: Os; label: string }[] = [
  { id: "macos", label: "macOS" },
  { id: "linux", label: "Linux" },
  { id: "windows", label: "Windows" },
];

// Branded dist host. Redirects to the installers in the repo and the binaries
// on GitHub Releases (see next.config.mjs).
const BASE = "https://get.tokenmoth.com";
const CURL = `curl -fsSL ${BASE}/install.sh | sh`;
const PWSH = `irm ${BASE}/install.ps1 | iex`;

// How the user installs. npm is the default — OS-agnostic, no toolchain, and
// every Claude Code user already has Node. `script` is the curl|sh / irm path
// for people without Node (and is OS-specific).
export type Method = "npm" | "script";

export const METHOD_OPTIONS: { id: Method; label: string }[] = [
  { id: "npm", label: "npm" },
  { id: "script", label: "script" },
];

// The install line(s) for an OS. Windows uses the native PowerShell installer;
// macOS/Linux share the curl|sh path.
export function installLines(os: Os): string[] {
  return os === "windows" ? [PWSH] : [CURL];
}

// npx reuses a cached copy for a bare package name, so an old build could
// keep answering (#263); @latest always resolves the current release.
// -y skips npx's first-run "Ok to proceed?" prompt.
const NPX = "npx -y tokenmoth@latest";

// Full command sequence for a method. `setupArgs` is the trailing argument
// string for `setup` (e.g. "--api-url …"). It never carries the key: setup
// asks for it and stores it in ~/.tokenmoth/credentials, so the key stays
// out of commands people copy, share and keep in shell history (#263).
// npm runs install + setup in a single `npx` line; the script path is the
// installer one-liner followed by a separate `tokenmoth setup`.
export function installSequence(method: Method, os: Os, setupArgs: string): string[] {
  const setup = `setup ${setupArgs}`.trim();
  if (method === "npm") return [`${NPX} ${setup}`];
  return [...installLines(os), `tokenmoth ${setup}`];
}

// The one-time history-import command. It reads the key setup saved, so it
// carries none. Idempotent server-side, so it's always safe to re-run.
export function backfillCommand(method: Method, apiUrl: string): string {
  const args = `--api-url ${apiUrl}`;
  return method === "npm" ? `${NPX} backfill ${args}` : `tokenmoth backfill ${args}`;
}

// Says whether tracking works (#398). npx puts no `tokenmoth` on the PATH, so npm
// users need the npx form.
export function statusCommand(method: Method): string {
  return method === "npm" ? `${NPX} status` : "tokenmoth status";
}

// For sessions an older CLI counted (#344). Setup comes first: it points the hooks
// at the new version, else the old one keeps sending old estimates. npm commands
// are the same on every OS.
export function recountCommands(apiUrl: string): [update: string, importAgain: string] {
  const [update] = installSequence("npm", "macos", `--api-url ${apiUrl}`);
  return [update, backfillCommand("npm", apiUrl)];
}

// Turns on the limits per repo (#346). It reads the key setup saved.
export function limitsCommand(apiUrl: string): string {
  return `${NPX} limits on --api-url ${apiUrl}`;
}

// Short caption shown under the install block. Only the script path has caveats
// (PowerShell on Windows); npm is the same everywhere.
export function methodNote(method: Method, os: Os): string | null {
  if (method === "npm") return "Works on macOS, Linux and Windows. Needs Node (you already have it for Claude Code).";
  if (os === "windows") return "Run in PowerShell. (On WSL, pick Linux instead.)";
  return null;
}

// Short caption shown under a segment; null when nothing extra is needed.
export function osNote(os: Os): string | null {
  if (os === "windows") {
    return "Run in PowerShell. (On WSL, pick Linux instead.)";
  }
  return null;
}

// Best-effort OS guess from the browser. Returns null when undetectable
// (e.g. server render) so callers can fall back to a stable default.
export function detectOs(): Os | null {
  if (typeof navigator === "undefined") return null;

  // userAgentData is the modern, UA-string-independent signal.
  const uaData = (navigator as Navigator & {
    userAgentData?: { platform?: string };
  }).userAgentData;
  const platform = (uaData?.platform || navigator.platform || "").toLowerCase();
  const ua = navigator.userAgent.toLowerCase();

  if (platform.includes("win") || ua.includes("windows")) return "windows";
  if (platform.includes("mac") || ua.includes("mac os")) return "macos";
  if (platform.includes("linux") || ua.includes("linux")) return "linux";
  return null;
}
