#!/usr/bin/env bash
# One ops view by name, or one ops check, read-only, through the ops-read edge function.
# Prints JSON. Copied into an app as scripts/ops_read.sh; reads OPS_READ_URL and OPS_READ_KEY
# from the app's .env.tools and nothing else. See references/readonly-queries.md.
#
#   bash scripts/ops_read.sh <view> [limit]        limit 1-1000, default 100
#   bash scripts/ops_read.sh --check <name> <arg>  arg: lower-case hex and -, e.g. a sha256 or a user id
set -euo pipefail
export LC_ALL=C   # [a-z] means ASCII lowercase only
usage() { echo 'usage: ops_read.sh <view> [limit] | ops_read.sh --check <name> <arg>' >&2; exit 2; }
if [ "${1-}" = --check ]; then
  [ $# -eq 3 ] || usage
  case $2 in '' | *[!a-z0-9_]*) echo 'check: a-z, 0-9 and _ only' >&2; exit 2 ;; esac
  case $3 in '' | *[!0-9a-f-]*) echo 'arg: lower-case hex and - only' >&2; exit 2 ;; esac
  [ ${#3} -le 64 ] || { echo 'arg: at most 64 characters' >&2; exit 2; }
  body="{\"check\":\"$2\",\"arg\":\"$3\"}"
else
  [ $# -ge 1 ] && [ $# -le 2 ] || usage
  case $1 in '' | *[!a-z0-9_]*) echo 'view: a-z, 0-9 and _ only' >&2; exit 2 ;; esac
  limit=${2-100}
  case $limit in '' | 0* | *[!0-9]* | ?????*) limit=0 ;; esac
  [ "$limit" -ge 1 ] && [ "$limit" -le 1000 ] || { echo 'limit: a number from 1 to 1000' >&2; exit 2; }
  body="{\"view\":\"$1\",\"limit\":$limit}"
fi
cd "$(dirname "$0")/.."
unset OPS_READ_URL OPS_READ_KEY   # an exported copy from the caller's shell must not reach curl
OPS_READ_URL='' OPS_READ_KEY=''
while IFS='=' read -r k v || [ -n "$k" ]; do
  v=${v%$'\r'}
  case $k in OPS_READ_URL | OPS_READ_KEY) printf -v "$k" '%s' "$v" ;; esac
done < .env.tools
[ -n "$OPS_READ_URL" ] && [ -n "$OPS_READ_KEY" ] ||
  { echo '.env.tools needs OPS_READ_URL and OPS_READ_KEY (the owner sets them)' >&2; exit 2; }
# Not exported, and printf is a builtin: the key reaches curl on stdin (-H @-) only, never in
# its argv or environment.
printf 'x-ops-key: %s\n' "$OPS_READ_KEY" | curl -sS --fail-with-body -X POST -H @- \
  -H 'content-type: application/json' --data "$body" "$OPS_READ_URL"
