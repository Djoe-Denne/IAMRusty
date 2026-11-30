import { defineConfig } from "@playwright/test";

export default defineConfig({
  testDir: "./e2e",
  forbidOnly: Boolean(process.env.CI),
  use: {
    baseURL: process.env.AIFORALL_WEB_URL ?? "http://127.0.0.1:18085",
    browserName: "chromium",
  },
});
