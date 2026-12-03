import { defineConfig } from "@playwright/test";
import { fileURLToPath } from "node:url";

const web = fileURLToPath(new URL("../../", import.meta.url));
const out = fileURLToPath(new URL("../../../.tmp/atlas-browser/", import.meta.url));
const baseURL = "http://127.0.0.1:4189";
const channel = process.env.ATLAS_BROWSER_CHANNEL === "msedge" ? "msedge" : "chromium";

export default defineConfig({
  testDir: ".",
  testMatch: ["journey.spec.ts", "continuous.spec.ts", "world.spec.ts", "disclosure.spec.ts", "large.spec.ts", "semantic.spec.ts", "graph.spec.ts"],
  outputDir: out,
  workers: 1,
  timeout: 45_000,
  use: { baseURL, channel, viewport: { width: 1280, height: 800 }, locale: "fr-FR" },
  projects: [
    { name: "spatial", grepInvert: /without WebGL/ },
    { name: "no-gpu", grep: /without WebGL/, use: { launchOptions: { args: ["--disable-webgl"] } } },
  ],
  webServer: {
    cwd: web, url: baseURL, reuseExistingServer: false,
    command: "node node_modules/vite/bin/vite.js preview experiments/atlas --host 127.0.0.1 --port 4189 --strictPort --outDir ../../../.tmp/atlas-site",
  },
});
