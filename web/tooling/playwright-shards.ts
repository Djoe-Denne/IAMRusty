import { strict as assert } from "node:assert";
import type { JSONReport, JSONReportSuite, Reporter } from "@playwright/test/reporter";
import { isRecord } from "./contract-twin/validator.ts";

type Shard = { current: number; total: number };
type Run = { runId: string; attempt: number; sha: string; node: string };
type Report = Pick<JSONReport, "suites" | "errors" | "stats"> & { config: Pick<JSONReport["config"], "workers" | "shard"> };
const maxTests = 32;

// Adjacent tests often exercise the same long journey in different appearances.
// Interleave them instead of assigning the whole block to a single runner.
export function assignedIds(ids: string[], { current, total }: Shard): Set<string> {
  assert(Number.isSafeInteger(total) && total >= 2 && total <= ids.length, "Invalid Web shard count");
  assert(Number.isSafeInteger(current) && current >= 1 && current <= total, "Invalid Web shard index");
  assert(new Set(ids).size === ids.length, "Duplicate Playwright test ID");
  assert(Math.ceil(ids.length / total) <= maxTests, `More than ${String(maxTests)} Web tests per shard; add a CI shard`);
  return new Set(ids.slice().sort().filter((_, index) => index % total === current - 1));
}

export default class WebShardReporter implements Reporter {
  preprocess({ config, suite, testRun }: Parameters<NonNullable<Reporter["preprocess"]>>[0]) {
    if (config.shard) {
      const cases = suite.allTests();
      const assigned = assignedIds(cases.map(item => item.id), config.shard);
      assert(cases.every(item => testRun.mode(item.parent) !== "serial"), "Web shards require independent tests");
      testRun.skipSharding();
      for (const item of cases) if (!assigned.has(item.id)) testRun.exclude(item);
    }
    return Promise.resolve();
  }
}

function specs(suites: JSONReportSuite[]): JSONReportSuite["specs"] {
  return suites.flatMap(suite => [...suite.specs, ...specs(suite.suites ?? [])]);
}

/** Ship results and portable Istanbul counters only. Keep traces, request data and V8 source local. */
export function packShard(report: Report, files: string[], coverage: unknown, run: Run, shard: Shard) {
  assert.deepEqual(report.config.shard, shard, "Playwright executed a different shard");
  assert(report.errors.length === 0 && report.config.workers === 1, "Invalid Playwright run");
  const tests = specs(report.suites).map(spec => {
    const [test] = spec.tests;
    const result = test?.results[0];
    assert(spec.ok && spec.tests.length === 1 && test?.status === "expected" && test.expectedStatus === "passed"
      && test.results.length === 1 && result?.status === "passed" && result.retry === 0, "Web test did not pass exactly once");
    const { startTime, duration, workerIndex, parallelIndex, status, retry } = result;
    return { id: spec.id, startTime, duration, workerIndex, parallelIndex, status, retry };
  });
  assert(tests.length > 0 && tests.length <= maxTests && tests.length === report.stats.expected, "Invalid Web test count");
  assert.deepEqual(files.slice().sort(), tests.map(t => `${String(t.workerIndex)}-0-${t.id}.json`).sort(),
    "Expected one V8 capture per Web test");
  assert(isRecord(coverage) && Object.keys(coverage).length > 0, "Missing browser coverage");
  return { ...run, ...shard, tests, coverage };
}

/** GitHub may rerun just the failed matrix jobs. Select the newest attempt per shard within this run. */
export function latestShards(names: string[], run: Run, total: number) {
  const selected = new Map<number, { name: string; current: number; attempt: number }>();
  for (const name of names) {
    const match = /^web-e2e-shard-(local|[1-9]\d*)-([1-9]\d*)-a([1-9]\d*)$/.exec(name);
    assert(match && match[1] === run.runId, "Unexpected Web shard artifact");
    const current = Number(match[2]);
    const attempt = Number(match[3]);
    assert(current <= total && attempt <= run.attempt, "Foreign Web shard or future attempt");
    const previous = selected.get(current);
    if (!previous || previous.attempt < attempt) selected.set(current, { name, current, attempt });
  }
  assert(selected.size === total, "Missing Web shard artifact");
  return [...selected.values()].sort((a, b) => a.current - b.current);
}

/** Match executed IDs to a fresh, unfiltered Playwright --list, including all story tags and nested suites. */
export function mergeShards(inventory: Report, shards: { attempt: number; payload: unknown }[], run: Run) {
  assert(inventory.errors.length === 0 && !inventory.config.shard, "Invalid Web inventory");
  const cases = specs(inventory.suites);
  const byId = new Map(cases.map(spec => [spec.id, spec]));
  const ids = cases.map(spec => spec.id);
  const total = shards.length;
  assert(total >= 2, "Missing Web shards");
  let first = Infinity;
  let last = 0;
  const maps = shards.map(({ attempt, payload }, index) => {
    const current = index + 1;
    assert(isRecord(payload) && payload.current === current && payload.total === total
      && payload.sha === run.sha && payload.runId === run.runId && payload.node === run.node
      && payload.attempt === attempt && attempt >= 1 && attempt <= run.attempt, "Web shard identity mismatch");
    assert(isRecord(payload.coverage) && Object.keys(payload.coverage).length > 0, "Missing browser coverage");
    assert(Array.isArray(payload.tests), "Invalid Web shard results");
    const pending = assignedIds(ids, { current, total });
    for (const item of payload.tests) {
      assert(isRecord(item) && typeof item.id === "string" && pending.delete(item.id), "Unexpected or duplicate Web test");
      const spec = byId.get(item.id);
      const test = spec?.tests[0];
      assert(test && spec.tests.length === 1 && test.expectedStatus === "passed", "Unexpected Web test project");
      const { startTime, duration, workerIndex, parallelIndex, status, retry } = item;
      assert(status === "passed" && retry === 0 && typeof startTime === "string" && Number.isFinite(Date.parse(startTime))
        && typeof duration === "number" && Number.isFinite(duration) && duration >= 0
        && typeof workerIndex === "number" && Number.isSafeInteger(workerIndex) && parallelIndex === 0,
      "Invalid Web test result");
      first = Math.min(first, Date.parse(startTime));
      last = Math.max(last, Date.parse(startTime) + duration);
      test.status = "expected";
      test.results = [{ status, retry, startTime, duration, workerIndex, parallelIndex, shardIndex: current,
        errors: [], error: undefined, annotations: [], stdout: [], stderr: [], attachments: [] }];
    }
    assert(pending.size === 0, "Incomplete Web shard");
    return payload.coverage;
  });
  inventory.stats = { startTime: new Date(first).toISOString(), duration: last - first, expected: cases.length,
    skipped: 0, unexpected: 0, flaky: 0 };
  return maps;
}
