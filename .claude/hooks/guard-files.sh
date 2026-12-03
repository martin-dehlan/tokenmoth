#!/usr/bin/env bash
# skills@c6f9609 (managed by skills/sync.sh, edit it there)
# PreToolUse (Edit|Write|MultiEdit): refuse edits to generated files and to the secret files
# templates/secrets/gitignore-secrets.txt keeps out of git (env files, signing keys, service
# accounts). Reads the tool call JSON on stdin; prints a deny decision with the reason, or
# nothing. Pure bash: no interpreter to be missing, so it cannot fail open on a bare machine.
deny() {
  printf '{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"deny","permissionDecisionReason":"%s"}}\n' "$1"
  exit 0
}
input=$(cat)
re='"file_path"[[:space:]]*:[[:space:]]*"(([^"\\]|\\.)*)"'
[[ $input =~ $re ]] ||
  deny "guard-files: no file_path in the hook input, so the edit cannot be checked against generated and secret files. Use Edit or Write with a file_path."
# Match on the JSON string itself: \\ (a Windows separator) and every other escape become /.
bs='\'; sl='/'
p=${BASH_REMATCH[1]}; p=${p//"$bs$bs"/$sl}; p=${p//"$bs"/$sl}
while [[ $p == *"$sl$sl"* ]]; do p=${p//"$sl$sl"/$sl}; done
p="/$p"
keymsg="Signing key or credential file (git-ignored, holds secrets). The user puts it in place; name the file and what belongs in it instead of writing it."
shopt -s nocasematch   # .ENV is .env on macOS and Windows
case "$p" in
  *.g.dart|*.freezed.dart|*.gr.dart)
    deny "Generated file. Change the source (@riverpod, @freezed, Drift table) and run: dart run build_runner build" ;;
  *.example) ;;
  */.env|*/.env.*|*/.envrc|*/*.env|*/.dev.vars|*/.dev.vars.*)
    deny "Real env file (git-ignored, holds secrets). Edit the .example file; the user fills the real one." ;;
  *.jks|*.keystore|*/android/key.properties|*.p8|*.p12|*.pem|*.key|*.mobileprovision|\
  */service-account*.json|*/serviceAccount*.json|*-service-account.json)
    deny "$keymsg" ;;
  */secrets/*|*/credentials/*)
    # The two folders are key material at the project root. Deeper down the name is also a
    # settings page, an API route or a feature folder: there only non-source files are refused.
    root=${CLAUDE_PROJECT_DIR:-}; root=${root//"$bs"/$sl}
    while [[ $root == *"$sl$sl"* ]]; do root=${root//"$sl$sl"/$sl}; done
    root="/${root%/}"
    # (/secrets/ with one slash: the path was relative, so it starts at the project)
    case "$p" in "$root"/secrets/*|"$root"/credentials/*|/secrets/*|/credentials/*) deny "$keymsg" ;; esac
    case "$p" in
      *.dart|*.ts|*.tsx|*.js|*.jsx|*.mjs|*.cjs|*.css|*.scss|*.md|*.mdx|*.sql|*.html) ;;
      *) deny "$keymsg" ;;
    esac ;;
esac
exit 0
