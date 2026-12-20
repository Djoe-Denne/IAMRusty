import { mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { mergeUnitAndPlaywrightCoverage, portableBrowserCoverage } from "./merge-coverage.mjs";

describe("Playwright V8 + Vitest Istanbul coverage merger", () => {
  it("remaps browser V8 ranges into zero-hit unit files without duplicating LCOV SF records", async () => {
    const root = mkdtempSync(join(tmpdir(), "oodhive-cov-merge-"));
    try {
      const webRoot = join(root, "web");
      const srcDir = join(webRoot, "src");
      const reportsDir = join(webRoot, "coverage");
      const v8Dir = join(reportsDir, ".e2e-v8");
      mkdirSync(srcDir, { recursive: true });
      mkdirSync(v8Dir, { recursive: true });

      const sampleTs = [
        "export function greet(flag: boolean): string {",
        "  if (flag) {",
        '    return "browser-hit";',
        "  }",
        '  return "fallback";',
        "}",
        "",
      ].join("\n");
      const sampleFile = join(srcDir, "sample.ts");
      writeFileSync(sampleFile, sampleTs, "utf8");

      const compiledJs = [
        "export function greet(flag) {",
        "  if (flag) {",
        '    return "browser-hit";',
        "  }",
        '  return "fallback";',
        "}",
        "",
      ].join("\n");
      const rawMap = {
        version: 3,
        file: "sample.ts",
        sources: ["sample.ts"],
        sourcesContent: [sampleTs],
        names: [],
        mappings: "AAAA;AACA;AACA;AACA;AACA;AACA",
      };
      const inlineMap = Buffer.from(JSON.stringify(rawMap), "utf8").toString("base64");
      const sourceWithMap = `${compiledJs}//# sourceMappingURL=data:application/json;base64,${inlineMap}\n`;

      // Unit coverage starts at 0 hits for line 3 ("browser-hit")
      const unitCoverage = {
        [sampleFile]: {
          path: sampleFile,
          statementMap: {
            "0": { start: { line: 2, column: 2 }, end: { line: 4, column: 3 } },
            "1": { start: { line: 3, column: 4 }, end: { line: 3, column: 25 } },
            "2": { start: { line: 5, column: 2 }, end: { line: 5, column: 20 } },
          },
          fnMap: {
            "0": {
              name: "greet",
              decl: { start: { line: 1, column: 16 }, end: { line: 1, column: 21 } },
              loc: { start: { line: 1, column: 45 }, end: { line: 6, column: 1 } },
              line: 1,
            },
          },
          branchMap: {},
          s: { "0": 0, "1": 0, "2": 0 },
          f: { "0": 0 },
          b: {},
        },
      };
      const unitJsonPath = join(reportsDir, "coverage-final.json");
      writeFileSync(unitJsonPath, JSON.stringify(unitCoverage), "utf8");

      const fallbackStart = compiledJs.indexOf('  return "fallback";');
      const fallbackEnd = fallbackStart + '  return "fallback";'.length;
      writeFileSync(
        join(v8Dir, "0-0-e2e.json"),
        JSON.stringify({
          result: [
            {
              scriptId: "1",
              url: "http://127.0.0.1:15185/src/sample.ts",
              source: sourceWithMap,
              functions: [
                {
                  functionName: "greet",
                  isBlockCoverage: true,
                  ranges: [
                    { startOffset: 0, endOffset: compiledJs.length, count: 1 },
                    { startOffset: fallbackStart, endOffset: fallbackEnd, count: 0 },
                  ],
                },
              ],
            },
          ],
        }),
        "utf8",
      );

      const result = await mergeUnitAndPlaywrightCoverage({
        webRoot,
        reportsDir,
        unitJsonPath,
        v8Dir,
        projectRoot: root,
      });

      expect(result.unitFiles).toBe(1);
      expect(result.e2eFiles).toBe(1);
      expect(result.mergedFiles).toBe(1);

      const lcov = readFileSync(join(reportsDir, "lcov.info"), "utf8");
      const sfLines = lcov.split(/\r?\n/).filter((line) => line.startsWith("SF:"));
      expect(sfLines).toEqual(["SF:web/src/sample.ts"]);
      expect(lcov).toContain("FNDA:1,greet");
      expect(lcov).toContain("DA:3,1");

      const browser = await portableBrowserCoverage(webRoot, v8Dir);
      expect(Object.keys(browser)).toEqual(["src/sample.ts"]);
      expect(JSON.stringify(browser)).not.toContain(webRoot);
      const sharded = await mergeUnitAndPlaywrightCoverage({
        webRoot, reportsDir, unitJsonPath, projectRoot: root, browserMaps: [browser, structuredClone(browser)],
      });
      expect(sharded.e2eFiles).toBe(1);
      const merged = readFileSync(join(reportsDir, "lcov.info"), "utf8");
      expect(merged.match(/^SF:.+$/gm)).toEqual(["SF:web/src/sample.ts"]);
      expect(merged).toContain("FNDA:2,greet");
      expect(merged).toContain("DA:3,2");
      await expect(mergeUnitAndPlaywrightCoverage({
        webRoot, reportsDir, unitJsonPath, browserMaps: [{ "src/../other.ts": browser["src/sample.ts"] }],
      })).rejects.toThrow(/non-canonical/);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });
});
