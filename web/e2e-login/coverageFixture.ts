import { mkdirSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { test as base, expect } from "@playwright/test";

const coverageDir = process.env.AIFORALL_E2E_COVERAGE_DIR;

function shouldCollectScript(urlString: string): boolean {
  try {
    const parsed = new URL(urlString);
    if (!parsed.pathname.startsWith("/src/")) return false;
    if (parsed.pathname.includes(".test.") || parsed.pathname.endsWith(".d.ts")) return false;
    return true;
  } catch {
    return false;
  }
}

export const test = base.extend({
  page: async ({ page, browserName }, use, testInfo) => {
    const collect = Boolean(coverageDir) && browserName === "chromium";
    if (collect) {
      await page.coverage.startJSCoverage({
        resetOnNavigation: false,
        reportAnonymousScripts: false,
      });
    }
    try {
      await use(page);
    } finally {
      if (collect && coverageDir) {
        const entries = await page.coverage.stopJSCoverage();
        const filtered = entries.filter((entry) => shouldCollectScript(entry.url));
        if (filtered.length > 0) {
          mkdirSync(coverageDir, { recursive: true });
          const safeId = `${String(testInfo.workerIndex)}-${String(testInfo.repeatEachIndex)}-${testInfo.testId.replace(/[^A-Za-z0-9_-]/g, "_")}`;
          writeFileSync(
            resolve(coverageDir, `${safeId}.json`),
            JSON.stringify({ result: filtered }),
            "utf8",
          );
        }
      }
    }
  },
});

export { expect };
export type { BrowserContext, Locator, Page, Request, Route, TestInfo } from "@playwright/test";
