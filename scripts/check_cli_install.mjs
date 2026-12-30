// Installs the packed npm files with a freshly built CLI and uses it once, before a release.
//
// Usage: node scripts/check_cli_install.mjs <path to the built tokenmoth>      (Linux, macOS)
// Exit:  0 all steps passed, 1 a step failed.
//
// Everything happens in a temporary folder that is also the home folder, and with stand-in
// servers on this machine: no real settings, key, download or usage is touched.
// Needs node, npm, git, tar and openssl.
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import http from "node:http";
import https from "node:https";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.join(path.dirname(fileURLToPath(import.meta.url)), "..");
const binary = process.argv[2] && path.resolve(process.argv[2]);
const target = {
  "linux:x64": "x86_64-unknown-linux-gnu",
  "linux:arm64": "aarch64-unknown-linux-gnu",
  "darwin:x64": "x86_64-apple-darwin",
  "darwin:arm64": "aarch64-apple-darwin",
}[`${process.platform}:${process.arch}`];
if (!binary || !fs.existsSync(binary) || !target) {
  console.error("usage: node scripts/check_cli_install.mjs <built tokenmoth> (Linux or macOS)");
  process.exit(1);
}

const KEY = "tm_check0123456789abcdef";
const version = JSON.parse(fs.readFileSync(path.join(root, "npm/package.json"), "utf8")).version;
const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "tokenmoth-check-")));
const at = (...p) => path.join(tmp, ...p);
for (const d of ["home/app", "dist", "npm"]) fs.mkdirSync(at(d), { recursive: true });

// Without what npm, a proxy or this shell would add. The registry is a closed port: nothing may
// need it, and `npx` would send the package name to the real one for an audit.
const env = Object.fromEntries(
  Object.entries(process.env).filter(
    ([k]) => !/^npm_|_proxy$/i.test(k) && !/^(CLAUDE_CONFIG_DIR|TOKENMOTH_.*)$/.test(k),
  ),
);
Object.assign(env, {
  HOME: at("home"),
  npm_config_cache: at("cache"),
  npm_config_registry: "http://127.0.0.1:9",
  npm_config_audit: "false",
  npm_config_fund: "false",
  npm_config_update_notifier: "false",
});

/** Runs without a terminal; `out` holds stdout and stderr. */
function run(command, args, { input = "" } = {}) {
  return new Promise((resolve, reject) => {
    const child = spawn(command, args, { cwd: at("home/app"), env });
    let out = "";
    child.stdout.on("data", (d) => (out += d));
    child.stderr.on("data", (d) => (out += d));
    child.on("error", reject);
    child.on("close", (code) => resolve({ code, out }));
    child.stdin.on("error", () => {});
    child.stdin.end(input);
  });
}
async function ok(command, args, options) {
  const r = await run(command, args, options);
  assert.equal(r.code, 0, `${path.basename(command)} ${args.join(" ")}\n${r.out}`);
  return r.out;
}
async function until(what, test) {
  for (let i = 0; i < 100; i++) {
    if (test()) return;
    await new Promise((r) => setTimeout(r, 200));
  }
  assert.fail(`timed out: ${what}`);
}
const listen = (server) =>
  new Promise((r) => server.listen(0, "127.0.0.1", () => r(server.address().port)));

let step = 0;
const passed = (text) => console.log(`ok ${++step}  ${text}`);

// The API: `answer` is the status for reports and for the key check.
let answer = 202;
const reports = [];
const api = http.createServer((req, res) => {
  let body = "";
  req.on("data", (d) => (body += d));
  req.on("end", () => {
    if (req.method === "POST") reports.push({ url: req.url, status: answer, body });
    res.writeHead(answer, { "content-type": "application/json" });
    res.end(req.method === "GET" ? "[]" : "");
  });
});
let dist;

async function main() {
  const url = `http://127.0.0.1:${await listen(api)}`;

  // The files release.yml attaches to a GitHub Release, served over https as the installer needs.
  const name = `tokenmoth-${target}.tar.gz`;
  fs.copyFileSync(binary, at("dist/tokenmoth"));
  fs.chmodSync(at("dist/tokenmoth"), 0o755);
  // Only arm64 builds are signed by the linker, and only they need it (see release.yml).
  if (process.platform === "darwin" && process.arch === "arm64") execFileSync("codesign", ["--verify", "--strict", at("dist/tokenmoth")]);
  execFileSync("tar", ["-czf", at("dist", name), "-C", at("dist"), "tokenmoth"]);
  const hash = createHash("sha256").update(fs.readFileSync(at("dist", name))).digest("hex");
  fs.writeFileSync(at("dist", `${name}.sha256`), `${hash}\n`);
  fs.writeFileSync(
    at("cert.cnf"),
    "[req]\ndistinguished_name=dn\nx509_extensions=ext\nprompt=no\n[dn]\nCN=127.0.0.1\n[ext]\nsubjectAltName=IP:127.0.0.1\nbasicConstraints=critical,CA:TRUE\n",
  );
  execFileSync(
    "openssl",
    ["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1", "-config", at("cert.cnf"), "-keyout", at("key.pem"), "-out", at("cert.pem")],
    { stdio: "ignore" },
  );
  dist = https.createServer({ key: fs.readFileSync(at("key.pem")), cert: fs.readFileSync(at("cert.pem")) }, (req, res) => {
    const file = at("dist", path.basename(req.url));
    if (!fs.existsSync(file)) return res.writeHead(404).end();
    res.end(fs.readFileSync(file));
  });
  env.TOKENMOTH_DIST_BASE = `https://127.0.0.1:${await listen(dist)}`;
  env.NODE_EXTRA_CA_CERTS = at("cert.pem");

  await ok("npm", ["pack", path.join(root, "npm"), "--pack-destination", tmp]);
  const packed = at(`tokenmoth-${version}.tgz`);
  await ok("npm", ["install", "-g", "--prefix", at("npm"), packed]);
  const cli = at("npm/bin/tokenmoth");
  const shown = await ok(cli, ["--version"]);
  assert.equal(shown, `tokenmoth ${version}\n`);
  passed(`npm install of the packed files: ${shown.trim()}, no other output`);

  let r = await run(cli, ["status"]);
  assert.equal(r.code, 1, r.out);
  assert.match(r.out, /no hook in/);
  passed("status before setup names the missing hook");

  // As in a terminal, but the key comes from stdin.
  await ok(cli, ["setup", "--api-url", url], { input: `${KEY}\n` });
  const settings = at("home/.claude/settings.json");
  const command = JSON.parse(fs.readFileSync(settings, "utf8")).hooks.Stop[0].hooks[0].command;
  assert.ok(!command.includes(KEY), "the key is in the hook command");
  assert.equal(fs.statSync(at("home/.tokenmoth/credentials")).mode & 0o777, 0o600);
  const status = await ok(cli, ["status"]);
  assert.match(status, /accepts the key/);
  assert.ok(!status.includes(KEY));
  passed("setup, then status without a problem");

  // The hook as Claude Code runs it: this command in a shell, the session on stdin.
  const session = async (id) => {
    const transcript = at("home/.claude/projects/app", `${id}.jsonl`);
    fs.mkdirSync(path.dirname(transcript), { recursive: true });
    const line = {
      type: "assistant", sessionId: id, cwd: at("home/app"), timestamp: new Date().toISOString(),
      message: { id: `m-${id}`, role: "assistant", model: "claude-opus-5-5", usage: { input_tokens: 1, output_tokens: 2 } },
    };
    fs.writeFileSync(transcript, `${JSON.stringify(line)}\n`);
    const input = JSON.stringify({ session_id: id, cwd: at("home/app"), transcript_path: transcript });
    await ok("sh", ["-c", command], { input });
    return transcript;
  };
  const sent = (id, code) => reports.some((r) => r.status === code && r.body.includes(`"${id}"`));

  answer = 503;
  const first = await session("first");
  await until("the report that fails", () => sent("first", 503));
  assert.match((await run(cli, ["status"])).out, /1 session\(s\) wait to be sent/);
  // A later session sends only what has been quiet for a while.
  const earlier = new Date(Date.now() - 10 * 60_000);
  fs.utimesSync(first, earlier, earlier);
  answer = 202;
  await session("second");
  await until("the second report", () => sent("second", 202));
  await until("the first report again", () => sent("first", 202));
  assert.ok(reports.every((r) => !r.body.includes(tmp)), "a report holds an absolute path");
  passed("a report that failed is sent by the next session");

  assert.match(await ok(cli, ["status"]), /last report sent/);
  answer = 401;
  r = await run(cli, ["status"]);
  assert.equal(r.code, 1, r.out);
  assert.match(r.out, /does not accept the key/);
  answer = 202;
  passed("status shows the last report and names a revoked key");

  assert.match(await ok("npx", ["-y", "--package", packed, "tokenmoth", "status"]), /accepts the key/);
  passed("status through npx");

  await ok(cli, ["uninstall"]);
  assert.ok(!fs.readFileSync(settings, "utf8").includes("tokenmoth"), "a hook is left");
  assert.ok(!fs.existsSync(at("home/.tokenmoth/sessions")));
  passed("uninstall removes the hooks and the notes");
}

let failed = false;
try {
  await main();
  console.log(`all ${step} steps passed: tokenmoth ${version} on ${process.platform} ${process.arch} ${os.release()}`);
} catch (e) {
  failed = true;
  console.error(`FAILED after step ${step}: ${e.message}`);
}
api.close();
dist?.close();
fs.rmSync(tmp, { recursive: true, force: true, maxRetries: 5 });
process.exit(failed ? 1 : 0);
