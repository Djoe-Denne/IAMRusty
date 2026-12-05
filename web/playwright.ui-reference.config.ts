import { defineConfig } from "@playwright/test";

const baseURL = "http://127.0.0.1:15183";

export default defineConfig({
  testDir: "./e2e-reference",
  outputDir: "./test-results/ui-reference",
  forbidOnly: Boolean(process.env.CI),
  workers: 1,
  retries: 0,
  reporter: "list",
  use: {
    baseURL,
    browserName: "chromium",
    ...(process.env.CI ? {} : { channel: "chrome" }),
    viewport: { width: 1280, height: 900 },
    trace: "retain-on-failure",
    screenshot: "only-on-failure",
  },
  webServer: {
    command: `"${process.execPath}" ./node_modules/vite/bin/vite.js --host 127.0.0.1 --port 15183 --strictPort`,
    url: baseURL,
    reuseExistingServer: false,
    timeout: 30_000,
  },
});
