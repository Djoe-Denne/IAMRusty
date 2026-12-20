import type { JSONReportSpec, JSONReportTestResult } from "@playwright/test/reporter";
import { describe, expect, it } from "vitest";
import { assignedIds, latestShards, mergeShards, packShard } from "./playwright-shards.ts";

const run = { runId: "413", attempt: 2, sha: "a".repeat(40), node: "v26.13.1" };
const startTime = "2026-12-20T19:00:00.000Z";
const coverage = { "src/example.ts": { path: "src/example.ts" } };
const location = { file: "example.spec.ts", line: 1, column: 1 };

function spec(id: string, executed: boolean): JSONReportSpec {
  const result: JSONReportTestResult = {
    startTime, duration: 12, status: "passed", retry: 0, workerIndex: 0, parallelIndex: 0,
    annotations: [], error: undefined, errors: [], stdout: [{ text: "private-output" }], stderr: [],
    attachments: [{ name: "trace", path: "private-path", contentType: "application/zip" }],
  };
  return {
    ...location, id, title: `Example ${id}`, ok: true, tags: ["STORY-031"],
    tests: [{
      projectId: "", projectName: "", timeout: 30_000, expectedStatus: "passed", annotations: [],
      status: executed ? "expected" : "skipped", results: executed ? [result] : [],
    }],
  };
}

function report(ids: string[], current?: number) {
  return {
    config: { workers: 1, shard: current ? { current, total: 2 } : null },
    errors: [],
    stats: { startTime, duration: 0, expected: current ? ids.length : 0, unexpected: 0, skipped: current ? 0 : ids.length, flaky: 0 },
    suites: [{ ...location, title: location.file, specs: [],
      suites: [{ ...location, title: "Nested", specs: ids.map(id => spec(id, !!current)) }] }],
  };
}

function packet(current: number, ids: string[], attempt = 2) {
  const captures = ids.map(id => `0-0-${id}.json`);
  const payload = packShard(report(ids, current), captures, coverage, { ...run, attempt }, { current, total: 2 });
  return { attempt, payload };
}

describe("Playwright shard admission", () => {
  it("interleaves adjacent cases independently of discovery order and enforces the shard budget", () => {
    const ids = ["a2", "b2", "b1", "a1", "b3"];
    expect([...assignedIds(ids, { current: 1, total: 2 })]).toEqual(["a1", "b1", "b3"]);
    expect([...assignedIds(ids.reverse(), { current: 2, total: 2 })]).toEqual(["a2", "b2"]);
    expect(() => assignedIds(["a", "a"], { current: 1, total: 2 })).toThrow(/Duplicate/);
    expect(() => assignedIds(ids, { current: 0, total: 2 })).toThrow(/index/);
    expect(() => assignedIds(Array.from({ length: 65 }, (_, i) => String(i)), { current: 1, total: 2 })).toThrow(/add a CI shard/);
  });

  it("uses the last producer per shard for a partial rerun, rejecting missing or foreign artifacts", () => {
    const names = ["web-e2e-shard-413-2-a1", "web-e2e-shard-413-1-a2", "web-e2e-shard-413-1-a1"];
    expect(latestShards(names, run, 2).map(s => [s.current, s.attempt])).toEqual([[1, 2], [2, 1]]);
    expect(() => latestShards(names.slice(1), run, 2)).toThrow(/Missing/);
    expect(() => latestShards([...names, "web-e2e-shard-414-2-a2"], run, 2)).toThrow(/Unexpected/);
    expect(() => latestShards([...names, "web-e2e-shard-413-1-a3"], run, 2)).toThrow(/future/);
  });

  it("reconciles all executed IDs with the nested inventory and drops private reporter fields", () => {
    const inventory = report(["b", "a"]);
    const shards = [packet(1, ["a"]), packet(2, ["b"], 1)];
    expect(mergeShards(inventory, shards, run)).toEqual([coverage, coverage]);
    expect(inventory.stats).toMatchObject({ expected: 2, skipped: 0, unexpected: 0, flaky: 0 });
    const cases = inventory.suites[0]?.suites[0]?.specs;
    expect(cases?.map(s => s.tests[0]?.results[0]?.shardIndex)).toEqual([2, 1]);
    expect(cases?.every(s => s.tags[0] === "STORY-031" && s.tests[0]?.status === "expected")).toBe(true);
    expect(JSON.stringify({ shards, inventory })).not.toContain("private-");
  });

  it("rejects duplicate, missing, misplaced, stale and unsuccessful results", () => {
    const merge = (first: unknown) => mergeShards(report(["a", "b"]), [
      { attempt: 2, payload: first }, packet(2, ["b"]),
    ], run);
    const { payload } = packet(1, ["a"]);
    expect(() => merge({ ...payload, tests: [] })).toThrow(/Incomplete/);
    expect(() => merge({ ...payload, tests: [...payload.tests, ...payload.tests] })).toThrow(/duplicate/);
    expect(() => merge(packet(1, ["b"]).payload)).toThrow(/Unexpected/);
    expect(() => merge({ ...payload, sha: "b".repeat(40) })).toThrow(/identity/);
    expect(() => merge({ ...payload, attempt: 1 })).toThrow(/identity/);
    expect(() => merge({ ...payload, coverage: {} })).toThrow(/Missing browser coverage/);
    expect(() => merge({ ...payload, tests: [{ ...payload.tests[0], status: "skipped" }] })).toThrow(/result/);
    expect(() => packShard(report(["a"], 1), [], coverage, run, { current: 1, total: 2 })).toThrow(/V8 capture/);
  });
});
