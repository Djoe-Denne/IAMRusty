import { defineConfig } from "@playwright/test";

const baseURL = "http://127.0.0.1:15185";
const twinURL = "http://127.0.0.1:15186";
const jsonReportPath = process.env.AIFORALL_PLAYWRIGHT_JSON_REPORT;

export default defineConfig({
  testDir: "./e2e-login",
  outputDir: "./test-results/login",
  forbidOnly: Boolean(process.env.CI),
  workers: 1,
  retries: 0,
  reporter: jsonReportPath
    ? [["./tooling/playwright-shards.ts"], ["list"], ["json", { outputFile: jsonReportPath }]]
    : [["./tooling/playwright-shards.ts"], ["list"]],
  use: {
    baseURL,
    browserName: "chromium",
    ...(process.env.CI ? {} : { channel: "chrome" }),
    viewport: { width: 1280, height: 900 },
    trace: "retain-on-failure",
    screenshot: "only-on-failure",
  },
  webServer: [
    {
      command: `"${process.execPath}" ./tooling/contract-twin/cli.ts --port 15186`,
      url: `${twinURL}/iam/.well-known/jwks.json`,
      reuseExistingServer: false,
      timeout: 30_000,
    },
    {
      command: `"${process.execPath}" ./node_modules/vite/bin/vite.js --host 127.0.0.1 --port 15185 --strictPort`,
      url: baseURL,
      env: {
        ...process.env,
        AIFORALL_DEV_API: twinURL,
      },
      reuseExistingServer: false,
      timeout: 30_000,
    },
  ],
});
