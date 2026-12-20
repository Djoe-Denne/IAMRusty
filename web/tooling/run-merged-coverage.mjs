import { spawnSync } from "node:child_process";
import { rmSync } from "node:fs";
import { dirname, resolve } from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";
import { mergeUnitAndPlaywrightCoverage } from "./merge-coverage.mjs";

const currentDir = dirname(fileURLToPath(import.meta.url));
const webRoot = resolve(currentDir, "..");
const v8Dir = resolve(webRoot, "coverage/.e2e-v8");
const playwrightJsonReport = resolve(webRoot, "coverage/playwright-e2e.json");

rmSync(v8Dir, { recursive: true, force: true });
rmSync(playwrightJsonReport, { force: true });

const unitResult = spawnSync(
  process.execPath,
  ["./node_modules/vitest/vitest.mjs", "run", "--coverage"],
  {
    cwd: webRoot,
    stdio: "inherit",
    env: process.env,
  },
);
if (unitResult.status !== 0) {
  process.exit(unitResult.status ?? 1);
}

const e2eResult = spawnSync(
  process.execPath,
  ["./node_modules/@playwright/test/cli.js", "test", "--config", "playwright.login.config.ts"],
  {
    cwd: webRoot,
    stdio: "inherit",
    env: {
      ...process.env,
      AIFORALL_E2E_COVERAGE_DIR: v8Dir,
      AIFORALL_PLAYWRIGHT_JSON_REPORT: playwrightJsonReport,
    },
  },
);
if (e2eResult.status !== 0) {
  rmSync(v8Dir, { recursive: true, force: true });
  process.exit(e2eResult.status ?? 1);
}

try {
  const merged = await mergeUnitAndPlaywrightCoverage({ webRoot });
  process.stdout.write(
    `Combined Unit + Playwright E2E LCOV ready: ${String(merged.e2eFiles)} browser-executed modules merged across ${String(merged.mergedFiles)} total Web modules (lines=${String(merged.summary.lines.pct)}%, branches=${String(merged.summary.branches.pct)}%, functions=${String(merged.summary.functions.pct)}%)\n`,
  );
} finally {
  rmSync(v8Dir, { recursive: true, force: true });
}
