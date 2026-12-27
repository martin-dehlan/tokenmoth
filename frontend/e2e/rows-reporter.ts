// One line per card row: id, pass/fail, the first line of each failed
// assertion and the screenshots. Written to test-results/rows.txt; this file
// is the agent run an owner card links. A failed setup step or a run that
// never reached the rows (web server, config) shows up too, so an empty or
// short file never reads as green.
import { mkdirSync, writeFileSync } from "node:fs";
import path, { join } from "node:path";
import type { FullResult, Reporter, TestCase, TestError, TestResult } from "@playwright/test/reporter";

const firstLine = (e: TestError) => (e.message ?? String(e.value ?? "")).split("\n")[0].replace(/\x1b\[[0-9;]*m/g, "");

// Always forward slashes: package-run.mjs reads these lines back, and Windows
// separates with backslashes (#382). The tests pass path.win32 as `p`.
export const rowPath = (file: string, cwd = process.cwd(), p: Pick<typeof path, "relative" | "sep"> = path) =>
  p.relative(cwd, file).split(p.sep).join("/");

export default class RowsReporter implements Reporter {
  private lines: string[] = [];
  private globalErrors: string[] = [];

  onTestEnd(test: TestCase, result: TestResult) {
    const ok = result.status === "passed" && result.errors.length === 0;
    const errs = result.errors.map((e) => `    ✗ ${firstLine(e)}`);
    if (!/^[A-Z]\d+ · /.test(test.title)) {
      // Setup steps are not rows; only their failures are worth a line.
      if (!ok) this.lines.push(`FAIL  setup: ${test.title}`, ...errs);
      return;
    }
    const shots = result.attachments
      .filter((a) => a.path && a.contentType === "image/png")
      .map((a) => rowPath(a.path!));
    this.lines.push(`${ok ? "PASS" : "FAIL"}  ${test.title}`, ...errs, ...shots.map((s) => `    ${s}`));
  }

  onError(error: TestError) {
    this.globalErrors.push(`    ✗ ${firstLine(error)}`);
  }

  onEnd(result: FullResult) {
    const tail = [`RUN   ${result.status}`, ...this.globalErrors];
    const dir = join(process.cwd(), "test-results");
    mkdirSync(dir, { recursive: true });
    writeFileSync(join(dir, "rows.txt"), [...this.lines, ...tail].join("\n") + "\n");
  }
}
