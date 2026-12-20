import { existsSync, globSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { dirname, relative, resolve } from "node:path";
import process from "node:process";
import { fileURLToPath, pathToFileURL, URL } from "node:url";
import { mergeScriptCovs } from "@bcoe/v8-coverage";
import { createCoverageMap } from "@vitest/istanbul-lib-coverage";
import * as libReport from "@vitest/istanbul-lib-report";
import astV8ToIstanbul from "ast-v8-to-istanbul";
import { fromSource, removeComments } from "convert-source-map";
import { parseAstAsync } from "vitest/node";

const currentDir = dirname(fileURLToPath(import.meta.url));
const DEFAULT_WEB_ROOT = resolve(currentDir, "..");

function toPosix(filePath) {
  return filePath.replace(/\\/g, "/");
}

function canonicalKey(filePath) {
  const abs = resolve(filePath);
  return process.platform === "win32" ? toPosix(abs).toLowerCase() : toPosix(abs);
}

function isApplicationSource(webRoot, absFile) {
  const rel = toPosix(relative(webRoot, absFile));
  return (
    rel.startsWith("src/")
    && !rel.includes("..")
    && (rel.endsWith(".ts") || rel.endsWith(".tsx"))
    && !rel.endsWith(".d.ts")
    && !rel.endsWith(".test.ts")
    && !rel.endsWith(".test.tsx")
  );
}

function shouldIgnoreAstNode(node, type) {
  if (
    type === "statement"
    && node.type === "VariableDeclarator"
    && node.id?.type === "Identifier"
    && node.id.name.startsWith("__vite_ssr_import_")
  ) {
    return true;
  }
  if (
    type === "branch"
    && node.type === "ConditionalExpression"
  ) {
    const test = node.test?.type === "UnaryExpression" && node.test.operator === "!"
      ? node.test.argument
      : node.test;
    if (
      test?.type === "MemberExpression"
      && test.object?.type === "Identifier"
      && test.object.name.startsWith("__vite__cjsImport")
      && test.property?.type === "Identifier"
      && test.property.name === "__esModule"
    ) {
      return true;
    }
  }
  if (
    type === "statement"
    && node.type === "VariableDeclarator"
    && node.init?.type === "CallExpression"
    && node.init.callee?.type === "ArrowFunctionExpression"
    && node.init.arguments?.[0]?.type === "Identifier"
    && node.init.arguments[0].name.startsWith("__vite__cjsImport")
  ) {
    return "ignore-this-and-nested-nodes";
  }
  return false;
}

export async function remapPlaywrightV8Directory(options) {
  const { webRoot, v8Dir, pathByCanonicalKey } = options;
  const mergedBySourceFile = new Map();
  if (!existsSync(v8Dir)) {
    return createCoverageMap({});
  }

  for (const name of readdirSync(v8Dir).sort()) {
    if (!name.endsWith(".json")) continue;
    const payload = JSON.parse(readFileSync(resolve(v8Dir, name), "utf8"));
    const entries = Array.isArray(payload?.result) ? payload.result : [];
    for (const entry of entries) {
      if (typeof entry?.url !== "string" || typeof entry?.source !== "string" || !Array.isArray(entry?.functions)) {
        continue;
      }
      let pathname;
      try {
        pathname = decodeURIComponent(new URL(entry.url).pathname);
      } catch {
        continue;
      }
      if (!pathname.startsWith("/src/")) continue;
      const absFile = resolve(webRoot, pathname.slice(1));
      if (!existsSync(absFile) || !isApplicationSource(webRoot, absFile)) continue;

      const key = canonicalKey(absFile);
      const prev = mergedBySourceFile.get(key);
      if (!prev) {
        mergedBySourceFile.set(key, {
          absFile,
          source: entry.source,
          covs: [{ scriptId: entry.scriptId ?? "0", url: absFile, functions: entry.functions }],
        });
      } else if (prev.source === entry.source) {
        prev.covs.push({ scriptId: entry.scriptId ?? "0", url: absFile, functions: entry.functions });
      }
    }
  }

  const playwrightMap = createCoverageMap({});
  for (const [key, item] of mergedBySourceFile.entries()) {
    const mergedCov = mergeScriptCovs(item.covs);
    if (!mergedCov) continue;
    const extracted = fromSource(item.source);
    const rawMap = extracted ? extracted.toObject() : null;
    const cleanCode = extracted ? removeComments(item.source) : item.source;
    const targetPath = pathByCanonicalKey.get(key) ?? toPosix(item.absFile);
    const fileUrl = pathToFileURL(item.absFile).href;
    if (rawMap) {
      rawMap.sources = [fileUrl];
    }
    const ast = await parseAstAsync(cleanCode);
    const remapped = await astV8ToIstanbul({
      code: cleanCode,
      ...(rawMap ? { sourceMap: rawMap } : {}),
      ast,
      coverage: {
        url: fileUrl,
        functions: mergedCov.functions,
      },
      ignoreNode: shouldIgnoreAstNode,
    });
    for (const [remappedPath, fileCovData] of Object.entries(remapped)) {
      const remappedKey = canonicalKey(remappedPath);
      const finalPath = pathByCanonicalKey.get(remappedKey) ?? targetPath;
      playwrightMap.merge({
        [finalPath]: {
          ...fileCovData,
          path: finalPath,
        },
      });
    }
  }
  return playwrightMap;
}

// Remap on each browser runner, before crossing the artifact boundary. A
// different checkout path (or Vite transform) must not discard another shard.
export async function portableBrowserCoverage(webRoot, v8Dir) {
  const map = await remapPlaywrightV8Directory({ webRoot, v8Dir, pathByCanonicalKey: new Map() });
  return Object.fromEntries(map.files().map(file => {
    const path = toPosix(relative(webRoot, file));
    return [path, { ...map.fileCoverageFor(file).toJSON(), path }];
  }));
}

function mergeBrowserMaps(webRoot, paths, maps) {
  const result = createCoverageMap({});
  for (const map of maps) {
    if (Object.keys(map).length === 0) throw new Error("Empty Playwright coverage shard");
    for (const [file, data] of Object.entries(map)) {
      const local = paths.get(canonicalKey(resolve(webRoot, file)));
      if (!local || data?.path !== file || toPosix(relative(webRoot, local)) !== file) {
        throw new Error("Playwright shard contains a non-canonical application path");
      }
      result.addFileCoverage({ ...data, path: local });
    }
  }
  return result;
}

export async function mergeUnitAndPlaywrightCoverage(options = {}) {
  const webRoot = resolve(options.webRoot ?? DEFAULT_WEB_ROOT);
  const reportsDir = resolve(options.reportsDir ?? resolve(webRoot, "coverage"));
  const unitJsonPath = resolve(options.unitJsonPath ?? resolve(reportsDir, "coverage-final.json"));
  const v8Dir = resolve(options.v8Dir ?? resolve(reportsDir, ".e2e-v8"));
  const projectRoot = resolve(
    options.projectRoot ?? process.env.AIFORALL_SONAR_PROJECT_ROOT ?? resolve(webRoot, ".."),
  );

  if (!existsSync(unitJsonPath)) {
    throw new Error(`Missing Vitest Istanbul JSON report: ${unitJsonPath}`);
  }

  const rawUnit = JSON.parse(readFileSync(unitJsonPath, "utf8"));
  const pathByCanonicalKey = new Map();
  const normalizedUnit = {};

  for (const rel of globSync("src/**/*.{ts,tsx}", { cwd: webRoot })) {
    const abs = resolve(webRoot, rel);
    if (isApplicationSource(webRoot, abs)) {
      pathByCanonicalKey.set(canonicalKey(abs), toPosix(abs));
    }
  }

  for (const [origPath, data] of Object.entries(rawUnit)) {
    const abs = resolve(origPath);
    if (!existsSync(abs) || !isApplicationSource(webRoot, abs)) continue;
    const key = canonicalKey(abs);
    const canonicalPath = toPosix(abs);
    pathByCanonicalKey.set(key, canonicalPath);
    normalizedUnit[canonicalPath] = { ...data, path: canonicalPath };
  }

  const combinedMap = createCoverageMap(normalizedUnit);
  const playwrightMap = options.browserMaps
    ? mergeBrowserMaps(webRoot, pathByCanonicalKey, options.browserMaps)
    : await remapPlaywrightV8Directory({ webRoot, v8Dir, pathByCanonicalKey });
  combinedMap.merge(playwrightMap);

  const context = libReport.createContext({
    dir: reportsDir,
    coverageMap: combinedMap,
  });
  const lcovReport = await libReport.createAsync("lcovonly", {
    projectRoot: toPosix(projectRoot),
    file: "lcov.info",
  });
  lcovReport.execute(context);

  const lcovPath = resolve(reportsDir, "lcov.info");
  if (existsSync(lcovPath)) {
    const normalizedLcov = readFileSync(lcovPath, "utf8")
      .split(/\r?\n/)
      .map((line) => (line.startsWith("SF:") ? `SF:${toPosix(line.slice(3))}` : line))
      .join("\n");
    writeFileSync(lcovPath, normalizedLcov, "utf8");
  }

  const summaryReport = await libReport.createAsync("text-summary", {});
  summaryReport.execute(context);

  return {
    unitFiles: Object.keys(normalizedUnit).length,
    e2eFiles: playwrightMap.files().length,
    mergedFiles: combinedMap.files().length,
    summary: combinedMap.getCoverageSummary().toJSON(),
  };
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const result = await mergeUnitAndPlaywrightCoverage();
  process.stdout.write(
    `Merged Web coverage: unit=${String(result.unitFiles)} files, e2e=${String(result.e2eFiles)} files -> total=${String(result.mergedFiles)} files (lines=${String(result.summary.lines.pct)}%)\n`,
  );
}
