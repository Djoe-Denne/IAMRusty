import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, statSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import process from "node:process";
import test from "node:test";
import { checkNames } from "./inventory.mjs";
import { buildEnvironment, stageInputs } from "./inputs.mjs";

const manifest = { scripts: { build: "vite build" } };
const vite = {
  version: "8.4.1",
  resolved: "https://registry.npmjs.org/vite/-/vite-8.4.1.tgz",
  integrity: `sha512-${"A".repeat(86)}==`,
};
const lock = { lockfileVersion: 3, packages: { "": {}, "node_modules/vite": vite } };

function project(t) {
  const root = mkdtempSync(join(tmpdir(), "web-inputs-"));
  t.after(() => rmSync(root, { recursive: true }));
  mkdirSync(join(root, "src"));
  mkdirSync(join(root, "tooling"));
  writeFileSync(join(root, "package.json"), JSON.stringify(manifest));
  writeFileSync(join(root, "package-lock.json"), JSON.stringify(lock));
  for (const file of ["index.html", "vite.config.ts", "tsconfig.json", "tooling/import-boundaries.ts", "src/main.tsx"]) {
    writeFileSync(join(root, file), `${file}\r\n`);
  }
  return root;
}

test("E1: stage exactly the production allowlist in a new directory, without rewriting content", (t) => {
  const root = project(t);
  for (const file of [".env.production", "src/.env.local", "src/example.key", "src/example.pem", "tooling/other.ts"]) {
    writeFileSync(join(root, file), "excluded");
  }
  for (const directory of ["dist", "node_modules", "public"]) {
    mkdirSync(join(root, directory));
    writeFileSync(join(root, directory, "stale"), "excluded");
  }
  const first = join(root, "first");
  const second = join(root, "second");
  const inputs = stageInputs(root, first);
  assert.deepEqual(inputs, stageInputs(root, second));
  assert.deepEqual(inputs.map(({ path }) => path), [
    "index.html", "package-lock.json", "package.json", "src/main.tsx",
    "tooling/import-boundaries.ts", "tsconfig.json", "vite.config.ts",
  ]);
  assert.deepEqual(readdirSync(first).sort(), [
    "index.html", "package-lock.json", "package.json", "src", "tooling", "tsconfig.json", "vite.config.ts",
  ]);
  assert.deepEqual(readdirSync(join(first, "src")), ["main.tsx"]);
  assert.deepEqual(readdirSync(join(first, "tooling")), ["import-boundaries.ts"]);
  for (const { path } of inputs) {
    assert.deepEqual(readFileSync(join(first, path)), readFileSync(join(root, path)));
    assert.equal(statSync(join(first, path)).mtimeMs, 0);
  }
  assert.throws(() => stageInputs(root, first), /EEXIST/);
  writeFileSync(join(root, "src/main.tsx"), "changed");
  assert.notDeepEqual(inputs, stageInputs(root, join(root, "third")));
});

test("E1: reject links in production inputs and invalid build or dependency metadata", (t) => {
  const root = project(t);
  const stage = () => stageInputs(root, join(root, "new"));
  writeFileSync(join(root, "package.json"), JSON.stringify({ scripts: { build: "other" } }));
  assert.throws(stage, /vite build/);
  writeFileSync(join(root, "package.json"), JSON.stringify(manifest));
  for (const invalid of [
    {}, { ...vite, version: 42 }, { ...vite, integrity: "" }, { ...vite, integrity: [vite.integrity] },
    { ...vite, resolved: "file:other" }, { ...vite, link: true },
  ]) {
    writeFileSync(join(root, "package-lock.json"), JSON.stringify({
      ...lock, packages: { "": {}, "node_modules/vite": invalid },
    }));
    assert.throws(stage, /lock/i);
  }
  writeFileSync(join(root, "package-lock.json"), JSON.stringify(lock));
  symlinkSync(join(root, "tooling"), join(root, "src/linked"), "junction");
  assert.throws(stage, /link/i);
});

test("E1: ambiguous names fail on every host, including case-insensitive filesystems", () => {
  for (const name of ["", ".", "..", "a/b", "a\\b", "a:b", "a%2fb", "a?b", "a#b", "a.", "a ", "e\u0301", "NUL.js", "a\nb"]) {
    assert.throws(() => checkNames([name]), /ambiguous/i);
  }
  assert.throws(() => checkNames(["Main.js", "main.js"]), /ambiguous/i);
});

test("E1: the production process receives a fixed environment without caller overrides", () => {
  const env = buildEnvironment(tmpdir(), {
    VITE_OTHER: "unrelated", AIFORALL_DEV_API: "unused", NODE_OPTIONS: "unused",
    NODE_ENV: "development", LANG: "fr", TZ: "other", SOURCE_DATE_EPOCH: "123",
  });
  assert.equal(env.NODE_ENV, "production");
  assert.equal(env.TZ, "UTC");
  assert.equal(env.LANG, "C");
  assert.equal(env.LC_ALL, "C");
  assert.equal(env.SOURCE_DATE_EPOCH, "0");
  for (const name of ["VITE_OTHER", "AIFORALL_DEV_API", "NODE_OPTIONS"]) assert.ok(!(name in env));
});

test("E1: comparison accepts no release metadata and fails before installation on bad arguments", () => {
  for (const args of [["--sequence", "1"], ["--timestamp=now"], ["--compare-dist", "relative"]]) {
    const result = spawnSync(process.execPath, [join(import.meta.dirname, "reproduce.mjs"), ...args]);
    assert.equal(result.status, 1);
    assert.match(result.stderr.toString(), /usage/i);
    assert.equal(result.stdout.length, 0);
  }
});
