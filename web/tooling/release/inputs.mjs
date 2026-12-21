import { mkdirSync, utimesSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import process from "node:process";
import { ordered, readRegular, readTree, requireDirectory } from "./inventory.mjs";

// Keep in step with the frontend stage of runtime/web/Dockerfile.
const required = [
  "package.json", "package-lock.json", "index.html", "vite.config.ts",
  "tsconfig.json", "tooling/import-boundaries.ts",
];

function validateBuild(files) {
  const read = (path) => JSON.parse(files.find((file) => file.path === path).bytes.toString("utf8"));
  if (read("package.json").scripts?.build !== "vite build") {
    throw new Error("Expected the production command to be vite build");
  }
  const lock = read("package-lock.json");
  if (lock?.lockfileVersion !== 3 || !lock.packages?.["node_modules/vite"]) {
    throw new Error("Expected a v3 lockfile with Vite");
  }
  for (const [path, pkg] of Object.entries(lock.packages)) {
    if (path === "") continue;
    if (typeof pkg?.version !== "string" || !pkg.version || pkg.link ||
        typeof pkg.resolved !== "string" || !/^https:\/\/registry\.npmjs\.org\/[\w@./~-]+\.tgz$/u.test(pkg.resolved) ||
        typeof pkg.integrity !== "string" || !/^sha512-[A-Za-z0-9+/]{86}==$/u.test(pkg.integrity)) {
      throw new Error(`Expected an integrity-pinned registry package in the lockfile: ${path}`);
    }
  }
}

export function stageInputs(web, destination) {
  requireDirectory(join(web, "tooling"));
  const files = ordered([
    ...required.map((path) => readRegular(web, path)),
    ...readTree(web, "src", (name) => /^\.env|\.key$|\.pem$/iu.test(name)),
  ]);
  validateBuild(files);
  // Never reuse an installation, Vite cache, local configuration or dist directory.
  mkdirSync(destination);
  for (const { path, bytes } of files) {
    const file = join(destination, path);
    mkdirSync(dirname(file), { recursive: true });
    writeFileSync(file, bytes, { flag: "wx" });
    utimesSync(file, 0, 0);
  }
  return files;
}

export function buildEnvironment(home, host = process.env) {
  return {
    PATH: dirname(process.execPath),
    ...(host.SystemRoot ? { SystemRoot: host.SystemRoot } : {}),
    HOME: home, USERPROFILE: home, TMPDIR: home, TEMP: home, TMP: home,
    NODE_ENV: "production", TZ: "UTC", LANG: "C", LC_ALL: "C", SOURCE_DATE_EPOCH: "0",
  };
}
