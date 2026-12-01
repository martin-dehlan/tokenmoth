#!/usr/bin/env sh
# TokenMoth CLI installer (public). Downloads a prebuilt `tokenmoth` binary from
# the latest GitHub Release (no Rust needed).
#
#   curl -fsSL https://get.tokenmoth.com/install.sh | sh
#
# Env: TOKENMOTH_BIN_DIR  (default ~/.local/bin)
#      TOKENMOTH_DIST_BASE (override the download base, e.g. a self-hosted mirror)
set -eu

BASE="${TOKENMOTH_DIST_BASE:-https://github.com/martin-dehlan/tokenmoth/releases/latest/download}"
BINDIR="${TOKENMOTH_BIN_DIR:-$HOME/.local/bin}"
seen=""

os="$(uname -s)"
arch="$(uname -m)"
target=""
case "$os" in
  Darwin) case "$arch" in
    arm64) target="aarch64-apple-darwin" ;;
    x86_64) target="x86_64-apple-darwin" ;;
  esac ;;
  Linux) case "$arch" in
    x86_64) target="x86_64-unknown-linux-gnu" ;;
    aarch64 | arm64) target="aarch64-unknown-linux-gnu" ;;
  esac ;;
esac
[ -n "$target" ] || { echo "tokenmoth: unsupported platform $os/$arch" >&2; exit 1; }

# Pick a sha256 tool (macOS ships shasum; most Linux distros ship sha256sum).
if command -v sha256sum >/dev/null 2>&1; then
  sha_cmd="sha256sum"
elif command -v shasum >/dev/null 2>&1; then
  sha_cmd="shasum -a 256"
else
  echo "tokenmoth: need sha256sum or shasum to verify the download" >&2
  exit 1
fi

echo "→ downloading tokenmoth ($target)…"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
artifact="tokenmoth-$target.tar.gz"

# Download tarball + .sha256 sidecar from one host ($1).
fetch() {
  curl -fSsL "$1/$artifact" -o "$tmp/$artifact" &&
    curl -fSsL "$1/$artifact.sha256" -o "$tmp/$artifact.sha256"
}
fetch "$BASE" || { echo "tokenmoth: download from $BASE failed (see curl error above)" >&2; exit 1; }

# Verify the tarball against the published checksum before extracting.
expected="$(awk '{print $1}' "$tmp/$artifact.sha256")"
actual="$($sha_cmd "$tmp/$artifact" | awk '{print $1}')"
if [ -z "$expected" ] || [ "$expected" != "$actual" ]; then
  echo "tokenmoth: SHA-256 MISMATCH for $artifact" >&2
  echo "  expected: $expected" >&2
  echo "  actual:   $actual" >&2
  echo "  The download is corrupted or has been tampered with. Aborting." >&2
  exit 1
fi
echo "  ✓ sha256 verified"

tar -xzf "$tmp/$artifact" -C "$tmp"
mkdir -p "$BINDIR"
install -m 0755 "$tmp/tokenmoth" "$BINDIR/tokenmoth"

echo "✓ installed → $BINDIR/tokenmoth"
case ":$PATH:" in
  *":$BINDIR:"*) : ;;
  *) echo "  add to your shell profile:  export PATH=\"$BINDIR:\$PATH\"" ;;
esac

# Every `tokenmoth` on PATH, like `which -a`, with its version; the first one
# is what a new shell runs. An older build there (cargo install, npm -g)
# shadows this one, so say exactly what to remove (#263).
# Resolve a file to its physical path (symlinks and ../ removed), portably.
resolve() {
  f="$1"
  while [ -L "$f" ]; do
    l="$(readlink "$f")"
    case "$l" in /*) f="$l" ;; *) f="$(dirname "$f")/$l" ;; esac
  done
  echo "$(cd -P "$(dirname "$f")" 2>/dev/null && pwd)/$(basename "$f")"
}
# `tokenmoth --version` prints `tokenmoth x.y.z`; anything else counts as unknown.
version_of() {
  v="$("$1" --version 2>/dev/null | awk 'NR==1{print $NF}')"
  case "$v" in [0-9]*.[0-9]*.[0-9]*) echo "$v" ;; *) echo "" ;; esac
}
installed="$(resolve "$BINDIR/tokenmoth")"
new_ver="$(version_of "$BINDIR/tokenmoth")"
first=""
first_ver=""
echo "  tokenmoth on PATH (first one wins):"
old_ifs=$IFS
IFS=:
for dir in $PATH; do
  bin="${dir:-.}/tokenmoth"
  [ -f "$bin" ] && [ -x "$bin" ] || continue
  real="$(resolve "$bin")"
  case " $seen " in *" $real "*) continue ;; esac
  seen="${seen:-} $real"
  ver="$(version_of "$bin")"
  if [ -z "$first" ]; then first="$bin"; first_ver="$ver"; mark="→"; else mark=" "; fi
  echo "  $mark $bin  ${ver:-version unknown}"
done
IFS=$old_ifs
[ -n "$first" ] || echo "    none yet (add $BINDIR to PATH, see above)"
# Warn only when another build wins and it is older than the one just
# installed, or its version could not be read.
stale=""
if [ -n "$first" ] && [ "$(resolve "$first")" != "$installed" ]; then
  if [ -z "$first_ver" ] || [ -z "$new_ver" ]; then
    stale=1
  elif [ "$first_ver" != "$new_ver" ] &&
    [ "$(printf '%s\n%s\n' "$first_ver" "$new_ver" | sort -t. -k1,1n -k2,2n -k3,3n | head -n1)" = "$first_ver" ]; then
    stale=1
  fi
fi
if [ -n "$stale" ]; then
  target="$(readlink "$first" 2>/dev/null || true)"
  case "$first $target" in
    */.cargo/bin/*) fix="cargo uninstall tokenmoth-cli" ;;
    *node_modules/tokenmoth/*) fix="npm uninstall -g tokenmoth" ;;
    *) fix="rm '$(printf %s "$first" | sed "s/'/'\\\\''/g")'" ;;
  esac
  echo "⚠ $first (${first_ver:-version unknown}) runs when you type \`tokenmoth\`, not the ${new_ver:-unknown} just installed."
  echo "  remove it:  $fix"
fi
echo "  next:  tokenmoth setup --key <your-key> --api-url https://api.tokenmoth.com"
