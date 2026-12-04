import { defineConfig } from "@playwright/test";
import { fileURLToPath } from "node:url";

const web = fileURLToPath(new URL("../../", import.meta.url));
const out = fileURLToPath(new URL("../../../.tmp/atlas-browser/", import.meta.url));
const existingPreview = process.env.ATLAS_BROWSER_URL;
const baseURL = existingPreview ?? "http://127.0.0.1:4189";
if (existingPreview && !/^http:\/\/127\.0\.0\.1:\d+\/?$/.test(existingPreview))
  throw new Error("ATLAS_BROWSER_URL must point to a local Atlas preview");
const channel = process.env.ATLAS_BROWSER_CHANNEL === "msedge" ? "msedge" : "chromium";
const dist = process.env.ATLAS_BROWSER_OUT_DIR ?? "../../../.tmp/atlas-site";
if (!/^[\w./-]+$/.test(dist)) throw new Error("ATLAS_BROWSER_OUT_DIR must be a relative preview directory without spaces");

export default defineConfig({
  testDir: ".",
  testMatch: ["journey.spec.ts", "continuous.spec.ts", "world.spec.ts", "disclosure.spec.ts", "large.spec.ts", "semantic.spec.ts", "graph.spec.ts", "discovery.spec.ts", "observatory.spec.ts"],
  outputDir: out,
  workers: 1,
  timeout: 45_000,
  use: { baseURL, channel, viewport: { width: 1280, height: 800 }, locale: "fr-FR" },
  projects: [
    { name: "spatial", grepInvert: /without WebGL/ },
    { name: "no-gpu", grep: /without WebGL/, use: { launchOptions: { args: ["--disable-webgl"] } } },
  ],
  ...(existingPreview ? {} : { webServer: {
    cwd: web, url: baseURL, reuseExistingServer: false,
    command: `node node_modules/vite/bin/vite.js preview experiments/atlas --host 127.0.0.1 --port 4189 --strictPort --outDir ${dist}`,
  } }),
});
