// One line per card row: id, pass/fail, the first line of each failed
// assertion and the screenshots. Written to test-results/rows.txt; this file
// is the agent run an owner card links.
import { mkdirSync, writeFileSync } from "node:fs";
import { join, relative } from "node:path";
import type { Reporter, TestCase, TestResult } from "@playwright/test/reporter";

export default class RowsReporter implements Reporter {
  private lines: string[] = [];

  onTestEnd(test: TestCase, result: TestResult) {
    if (!/^[A-Z]\d+ · /.test(test.title)) return; // setup steps are not rows
    const status = result.status === "passed" && result.errors.length === 0 ? "PASS" : "FAIL";
    const shots = result.attachments
      .filter((a) => a.path && a.contentType === "image/png")
      .map((a) => relative(process.cwd(), a.path!));
    const errs = result.errors.map((e) => `    ✗ ${(e.message ?? "").split("\n")[0].replace(/\x1b\[[0-9;]*m/g, "")}`);
    this.lines.push(`${status}  ${test.title}`, ...errs, ...shots.map((s) => `    ${s}`));
  }

  onEnd() {
    const dir = join(process.cwd(), "test-results");
    mkdirSync(dir, { recursive: true });
    writeFileSync(join(dir, "rows.txt"), this.lines.join("\n") + "\n");
  }
}
