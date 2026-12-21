import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { dirname, isAbsolute, join, resolve } from "node:path";
import process from "node:process";
import { buildEnvironment, stageInputs } from "./inputs.mjs";
import { compareFiles, inventory, readAssets, sha256 } from "./inventory.mjs";

const web = resolve(import.meta.dirname, "../..");
const args = process.argv.slice(2);
if (args.length && (args.length !== 2 || args[0] !== "--compare-dist" || !isAbsolute(args[1]))) {
  throw new Error("Usage: npm run check:reproducible -- [--compare-dist <absolute-path>]");
}
if (!process.env.npm_execpath || !isAbsolute(process.env.npm_execpath) || !process.version.startsWith("v26.")) {
  throw new Error("Run check:reproducible through npm using Node 26");
}
const npm = realpathSync(process.env.npm_execpath);
const npmVersion = readJson(resolve(dirname(npm), "../package.json")).version;
const defaultCache = process.platform === "win32" ? join(process.env.LOCALAPPDATA ?? homedir(), "npm-cache") : join(homedir(), ".npm");
const cache = resolve(process.env.npm_config_cache ?? process.env.NPM_CONFIG_CACHE ?? defaultCache);

function readJson(path) {
  return JSON.parse(readFileSync(path, "utf8"));
}

function build(home, label) {
  mkdirSync(home);
  const cwd = join(home, "web");
  const inputs = stageInputs(web, cwd);
  const env = buildEnvironment(home);
  const options = { cwd, env, stdio: ["ignore", 2, 2] };
  process.stderr.write(`${label}: offline npm ci and production Vite build\n`);
  execFileSync(process.execPath, [
    npm, "ci", "--offline", "--ignore-scripts", "--include=dev", "--include=optional",
    "--no-audit", "--no-fund", "--no-update-notifier", "--cache", cache,
    "--userconfig", join(home, "user.npmrc"), "--globalconfig", join(home, "global.npmrc"),
  ], options);
  const vite = readJson(join(cwd, "node_modules/vite/package.json")).version;
  if (vite !== readJson(join(cwd, "package-lock.json")).packages["node_modules/vite"].version) {
    throw new Error("Installed Vite does not match the lockfile");
  }
  // Invoke the same locked CLI as `vite build`, without any lifecycle hooks.
  execFileSync(process.execPath, ["node_modules/vite/bin/vite.js", "build"], options);
  const assets = readAssets(join(cwd, "dist"));
  const json = inventory(assets);
  process.stderr.write(`${JSON.stringify({
    label, node: process.version, npm: npmVersion,
    platform: process.platform, arch: process.arch, vite,
    inputs: inputs.length, inputsSha256: sha256(inventory(inputs)),
    lockSha256: sha256(inputs.find(({ path }) => path === "package-lock.json").bytes),
    assets: assets.length, inventorySha256: sha256(json),
  })}\n`);
  return { inputs, assets, json };
}

function reproduce() {
  const reference = args.length ? readAssets(args[1]) : undefined;
  const scratch = mkdtempSync(join(tmpdir(), "web-repro-"));
  try {
    const first = build(join(scratch, "first"), "first");
    const second = build(join(scratch, "second"), "second");
    compareFiles(first.inputs, second.inputs);
    compareFiles(first.assets, second.assets);
    if (first.json !== second.json) throw new Error("Different unsigned inventories");
    if (reference) {
      compareFiles(first.assets, reference);
      process.stderr.write("Reference distribution matched both builds.\n");
    }
    return first.json;
  } finally {
    rmSync(scratch, { recursive: true, maxRetries: 3 });
  }
}

process.stdout.write(reproduce());
