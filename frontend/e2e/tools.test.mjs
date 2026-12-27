// Run with `npm test`. The scripts around the browser gate: screenshot paths in
// rows.txt, package-run.mjs and keys.mjs, with Windows paths on any system (#382).
import { test } from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmodSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, dirname, join, posix, win32 } from "node:path";
import { fileURLToPath } from "node:url";
import RowsReporter, { rowPath } from "./rows-reporter.ts";

const here = dirname(fileURLToPath(import.meta.url));
const HASH = "0123456789abcdef0123456789abcdef01234567";
const STEP = `test-results/export-X2-chromium/attachments/X2-settings-png-${HASH}.png`;
const AUTO = "test-results/export-X2-chromium/test-finished-1.png";

// A frontend folder with a space in its path and a copy of one script: the
// scripts find their root from their own location.
function sandbox(t, script) {
  const root = mkdtempSync(join(tmpdir(), "e2e tools-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  mkdirSync(join(root, "e2e"));
  copyFileSync(join(here, script), join(root, "e2e", script));
  return root;
}

function packageRun(root, rows) {
  mkdirSync(dirname(join(root, STEP)), { recursive: true });
  writeFileSync(join(root, STEP), "png");
  writeFileSync(join(root, "test-results", "rows.txt"), rows.join("\n") + "\n");
  // An empty PATH hides sips, so the PNG copy that Windows uses runs everywhere.
  return spawnSync(process.execPath, [join(root, "e2e", "package-run.mjs"), "demo"], {
    encoding: "utf8",
    env: { ...process.env, PATH: "" },
  });
}
const runsOf = (root) => (existsSync(join(root, "e2e", "runs")) ? readdirSync(join(root, "e2e", "runs")) : []);

test("rowPath writes forward slashes for Windows and POSIX paths", () => {
  const cwd = "C:\\work\\token moth\\frontend";
  assert.equal(rowPath(win32.join(cwd, STEP), cwd, win32), STEP);
  assert.equal(rowPath(`/work/frontend/${STEP}`, "/work/frontend", posix), STEP);
  // A backslash is a legal character in a POSIX file name, not a separator.
  assert.equal(rowPath("/work/a\\b.png", "/work", posix), "a\\b.png");
});

test("the reporter writes a row's screenshots relative to the frontend folder", (t) => {
  const root = mkdtempSync(join(tmpdir(), "e2e tools-"));
  const before = process.cwd();
  t.after(() => {
    process.chdir(before);
    rmSync(root, { recursive: true, force: true });
  });
  process.chdir(root);
  const reporter = new RowsReporter();
  reporter.onTestEnd(
    { title: "X2 · data export" },
    { status: "passed", errors: [], attachments: [{ path: join(process.cwd(), STEP), contentType: "image/png" }] },
  );
  reporter.onEnd({ status: "passed" });
  assert.equal(readFileSync(join(root, "test-results", "rows.txt"), "utf8"), `PASS  X2 · data export\n    ${STEP}\nRUN   passed\n`);
});

test("package-run copies the step screenshot of a run whose paths came from Windows", (t) => {
  const root = sandbox(t, "package-run.mjs");
  const cwd = "C:\\work\\frontend";
  const line = (p) => `    ${rowPath(win32.join(cwd, p), cwd, win32)}`;
  const r = packageRun(root, ["PASS  X2 · data export", line(STEP), line(AUTO), "RUN   passed"]);
  assert.equal(r.status, 0, r.stderr);
  const [run] = runsOf(root);
  assert.match(run, /^\d{4}-\d\d-\d\d-demo$/);
  const out = join(root, "e2e", "runs", run);
  assert.deepEqual(readdirSync(out).sort(), ["X2-X2-settings.png", "rows.txt"]);
  assert.equal(readFileSync(join(out, "rows.txt"), "utf8"), "PASS  X2 · data export\n    X2-X2-settings.png\nRUN   passed\n");
});

test("package-run fails on rows without a step screenshot and keeps the earlier package", (t) => {
  const root = sandbox(t, "package-run.mjs");
  assert.equal(packageRun(root, ["PASS  X2 · data export", `    ${STEP}`]).status, 0);
  const [run] = runsOf(root);
  // Only the automatic shot, then the backslash paths of the old reporter.
  for (const shot of [AUTO, STEP.replaceAll("/", "\\")]) {
    const r = packageRun(root, ["PASS  X2 · data export", `    ${shot}`]);
    assert.equal(r.status, 1);
    assert.match(r.stderr, /no step screenshot/);
    assert.ok(existsSync(join(root, "e2e", "runs", run, "X2-X2-settings.png")));
  }
});

test("package-run still packages a run that stopped before its first row", (t) => {
  const root = sandbox(t, "package-run.mjs");
  const r = packageRun(root, ["FAIL  setup: sign in", "RUN   failed"]);
  assert.equal(r.status, 0, r.stderr);
  assert.equal(runsOf(root).length, 1);
});

function runKeys(root, bin) {
  return spawnSync(process.execPath, [join(root, "e2e", "keys.mjs")], {
    encoding: "utf8",
    cwd: tmpdir(),
    env: { ...process.env, PATH: `${bin}${delimiter}${process.env.PATH}` },
  });
}

// The start of a .cmd shim (the ENOENT of #382) is exercised only when this
// runs on Windows: elsewhere a direct start finds the stand-in as well.
test("keys.mjs asks the CLI for the e2e project and reads CRLF output", (t) => {
  const root = sandbox(t, "keys.mjs");
  const bin = join(root, "bin");
  mkdirSync(bin);
  mkdirSync(join(root, "e2e", "supabase"));
  const status = { API_URL: "http://127.0.0.1:1", PUBLISHABLE_KEY: "fake-pub", SECRET_KEY: "fake-sec", DB_URL: "postgresql://127.0.0.1:2/x", JWT_SECRET: "fake-jwt" };
  writeFileSync(join(root, "e2e", "supabase", "status.txt"), Object.entries(status).map(([k, v]) => `${k}="${v}"\r\n`).join(""));
  // Stand-ins for the CLI: found only when folder and --workdir are right.
  writeFileSync(join(bin, "supabase"), '#!/bin/sh\ncat "$5/supabase/status.txt"\n');
  chmodSync(join(bin, "supabase"), 0o755);
  writeFileSync(join(bin, "supabase.cmd"), '@type "%5\\supabase\\status.txt"\r\n');
  const r = runKeys(root, bin);
  assert.equal(r.status, 0, r.stderr);
  const env = readFileSync(join(root, ".env.e2e.local"), "utf8");
  assert.match(env, /^E2E_SUPABASE_URL=http:\/\/127\.0\.0\.1:1$/m);
  assert.match(env, /^E2E_SUPABASE_JWT_SECRET=fake-jwt$/m);
  assert.doesNotMatch(r.stdout, /fake-/);
});

test("keys.mjs says what to check when the CLI fails, and writes no file", (t) => {
  const root = sandbox(t, "keys.mjs");
  const bin = join(root, "bin");
  mkdirSync(bin);
  writeFileSync(join(bin, "supabase"), "#!/bin/sh\nexit 1\n");
  chmodSync(join(bin, "supabase"), 0o755);
  writeFileSync(join(bin, "supabase.cmd"), "@exit /b 1\r\n");
  const r = runKeys(root, bin);
  assert.equal(r.status, 1);
  assert.match(r.stderr, /^e2e:keys: `supabase status` failed/);
  assert.equal(existsSync(join(root, ".env.e2e.local")), false);
});
