import { strict as assert } from "node:assert";
import { execFileSync, spawnSync } from "node:child_process";
import { lstatSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";
import { mergeUnitAndPlaywrightCoverage, portableBrowserCoverage } from "./merge-coverage.mjs";
import { latestShards, mergeShards, packShard } from "./playwright-shards.ts";

const currentDir = dirname(fileURLToPath(import.meta.url));
const webRoot = resolve(currentDir, "..");
const v8Dir = resolve(webRoot, "coverage/.e2e-v8");
const playwrightJsonReport = resolve(webRoot, "coverage/playwright-e2e.json");
const shardRoot = resolve(webRoot, "test-results/shards");
const playwright = ["./node_modules/@playwright/test/cli.js", "test", "--config", "playwright.login.config.ts"];

function run(args, env = {}) {
  const result = spawnSync(process.execPath, args, {
    cwd: webRoot, stdio: "inherit", env: { ...process.env, ...env },
  });
  if (result.error) throw result.error;
  if (result.status !== 0) throw new Error(`${args[0]} failed (${result.signal ?? result.status})`);
}

function identity() {
  const sha = execFileSync("git", ["rev-parse", "HEAD"], { cwd: webRoot, encoding: "utf8" }).trim();
  if (!process.env.GITHUB_ACTIONS) return { runId: "local", attempt: 1, sha, node: process.version };
  const { GITHUB_RUN_ID: runId, GITHUB_RUN_ATTEMPT: attempt } = process.env;
  assert(sha === process.env.GITHUB_SHA && /^[1-9]\d*$/.test(runId) && /^[1-9]\d*$/.test(attempt),
    "Missing or inconsistent GitHub Web shard identity");
  return { runId, attempt: Number(attempt), sha, node: process.version };
}

function runBrowser(args = []) {
  run([...playwright, ...args], {
    AIFORALL_E2E_COVERAGE_DIR: v8Dir,
    AIFORALL_PLAYWRIGHT_JSON_REPORT: playwrightJsonReport,
  });
}

async function produceShard(current, total) {
  const source = identity();
  const destination = source.runId === "local"
    ? resolve(shardRoot, `web-e2e-shard-local-${current}-a1`)
    : resolve(webRoot, "test-results");
  const file = resolve(destination, "shard.json");
  rmSync(file, { force: true });
  runBrowser(["--fully-parallel", `--shard=${current}/${total}`]);
  const report = JSON.parse(readFileSync(playwrightJsonReport, "utf8"));
  const coverage = await portableBrowserCoverage(webRoot, v8Dir);
  const packet = packShard(report, readdirSync(v8Dir), coverage, source, { current, total });
  mkdirSync(destination, { recursive: true });
  writeFileSync(file, JSON.stringify(packet), { flag: "wx" });
  process.stdout.write(`Playwright ${current}/${total}: ${packet.tests.length} tests with V8 coverage\n`);
}

function collectShards(total) {
  const source = identity();
  const selected = latestShards(readdirSync(shardRoot), source, total);
  const shards = selected.map(({ name, attempt }) => {
    const folder = resolve(shardRoot, name);
    const path = resolve(folder, "shard.json");
    assert(lstatSync(folder).isDirectory(), "Expected an isolated Web artifact directory");
    const stat = lstatSync(path);
    assert(stat.isFile() && stat.size <= 32 * 1024 * 1024, "Invalid Web shard file");
    return { attempt, payload: JSON.parse(readFileSync(path, "utf8")) };
  });
  // --list loads the exact checked-out specs without starting Chromium or a server.
  const inventory = resolve(webRoot, "test-results/playwright-inventory.json");
  rmSync(inventory, { force: true });
  run([...playwright, "--list", "--reporter=json"], { PLAYWRIGHT_JSON_OUTPUT_FILE: inventory });
  const report = JSON.parse(readFileSync(inventory, "utf8"));
  const maps = mergeShards(report, shards, source);
  writeFileSync(playwrightJsonReport, JSON.stringify(report), { flag: "wx" });
  process.stdout.write(`Playwright: ${report.stats.expected} distinct tests across ${selected.map(s => s.name).join(", ")}\n`);
  return maps;
}

async function main() {
  const [mode, ...rest] = process.argv.slice(2);
  const shard = /^--shard=([1-9]\d*)\/([1-9]\d*)$/.exec(mode);
  const merge = /^--merge-shards=([1-9]\d*)$/.exec(mode);
  assert(!rest.length && (!mode || shard || merge), "Use --shard=N/M or --merge-shards=M");
  rmSync(v8Dir, { recursive: true, force: true });
  rmSync(playwrightJsonReport, { force: true });
  if (shard) return produceShard(Number(shard[1]), Number(shard[2]));

  run(["./node_modules/vitest/vitest.mjs", "run", "--coverage"]);
  const browserMaps = merge ? collectShards(Number(merge[1])) : undefined;
  if (!merge) runBrowser();
  const merged = await mergeUnitAndPlaywrightCoverage({ webRoot, browserMaps });
  process.stdout.write(
    `Combined Unit + Playwright E2E LCOV ready: ${String(merged.e2eFiles)} browser-executed modules merged across ${String(merged.mergedFiles)} total Web modules (lines=${String(merged.summary.lines.pct)}%, branches=${String(merged.summary.branches.pct)}%, functions=${String(merged.summary.functions.pct)}%)\n`,
  );
}

try {
  await main();
} finally {
  rmSync(v8Dir, { recursive: true, force: true });
}
