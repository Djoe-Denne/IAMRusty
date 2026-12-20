import { describe, expect, it, vi } from "vitest";
import type { Scope } from "./administration";
import { changeDirectory, loadDirectory, parseChange, parseDirectory, type Publication } from "./directory";

const group = "e8f687bd-7a73-4754-83d6-b98a47c83436";
const project = "0283afee-fda6-4ccb-94e3-a44197ec3fe3";
const ruleId = "fe3bdc28-9ad3-4f90-bd7f-8995a8b69329";
const profile = "ef9a34e7-520b-46c6-8932-ae34c6282cd4";
const binding = "1b63c21a-d2ad-4ecc-a141-17661d0220c6";
const enrollment = { profile_id: profile, binding_id: binding, enrollment_id: ruleId };
const mapping = { group_id: group, project_id: null, access: "read" } as const;
const rule = { id: ruleId, mapping, revision: 3, confirmed: true };
const status = {
  result: "status", kind: "Scim", state: "complete", profile_id: profile, binding_id: binding, revision: 3, cursor: 2,
  report: { revision: 3, unresolved: 1, counts: { people: 1, groups: 0, edges: 0, withdrawals: 0 } },
  groups: [{ id: group, label: "Research" }], rules: [rule], pending_approval: false,
};
const current: Publication = {
  ...status, result: "status", kind: "Scim", state: "complete",
  report: { ...status.report.counts, unresolved: 1 },
};

describe("directory reports and decisions", () => {
  it("keeps the previous revision separate from an incomplete read, including a pending approval", () => {
    const incomplete = parseDirectory({ ...status, kind: "Ad", state: "incomplete", pending_approval: true });
    expect(incomplete).toEqual({ ...current, kind: "Ad", state: "incomplete", pending_approval: true });
    expect(parseDirectory({ ...status, report: null, revision: 0, cursor: 0, rules: [], groups: [], state: "ready" }))
      .toMatchObject({ report: null, revision: 0 });
    expect(parseDirectory({ result: "enrollment", pending: enrollment })).toEqual({ result: "enrollment", pending: enrollment });
  });

  it("refuses duplicate IDs, unsafe counts, unknown modes and inconsistent history", () => {
    for (const invalid of [
      null, { result: "enrollment", pending: {} }, { ...status, kind: "constructor" }, { ...status, state: "lost" },
      { ...status, cursor: -1 }, { ...status, revision: Number.MAX_SAFE_INTEGER + 1 },
      { ...status, groups: [...status.groups, ...status.groups] }, { ...status, groups: [{ id: group, label: "\n" }] },
      { ...status, rules: [rule, rule] }, { ...status, rules: [{ ...rule, confirmed: false }] },
      { ...status, rules: [{ ...rule, revision: 4 }] }, { ...status, rules: [{ ...rule, mapping: { ...mapping, access: "admin" } }] },
      { ...status, report: { ...status.report, revision: 2 } }, { ...status, pending_approval: "yes" },
      { ...status, report: { ...status.report, counts: { ...status.report.counts, edges: -2 } } },
    ]) expect(() => parseDirectory(invalid)).toThrow();
  });

  it("requires the same enrollment, group, scope, revision and operation when accepting receipts", () => {
    const initial = { result: "enrollment", pending: null } as const;
    const enroll = { action: "enroll", ...enrollment } as const;
    expect(parseChange({ result: "managed", ...enrollment }, enroll, initial)).toEqual({ result: "managed" });
    expect(() => parseChange({ result: "managed", ...enrollment, binding_id: project }, enroll, initial)).toThrow();
    expect(() => parseChange({ ...status, cursor: 1 }, { action: "pull" }, current)).toThrow();
    expect(() => parseChange({ ...status, profile_id: binding }, { action: "pull" }, current)).toThrow();
    const preview = { result: "rule", rule: { ...rule, confirmed: false } };
    expect(parseChange(preview, { action: "preview", mapping }, current)).toEqual(preview);
    expect(() => parseChange(preview, { action: "preview", mapping: { ...mapping, project_id: project } }, current)).toThrow();
    expect(() => parseChange(preview, { action: "confirm", preview_id: ruleId }, current)).toThrow();
    expect(() => parseChange(preview, { action: "revoke", rule_id: project }, current)).toThrow();
    expect(() => parseChange({ result: "resolution", applied_revision: null },
      { action: "approve", review_id: ruleId }, current)).toThrow();
    expect(parseChange({ result: "resolution", applied_revision: null }, { action: "settle" }, current))
      .toEqual({ result: "resolution", applied_revision: null });
  });

  it("does not claim a recovery for another revision, multiple people or a partial withdrawal response", () => {
    const target = { issuer: "https://iam.example", subject: project };
    for (const preview of [{ id: ruleId, revision: 3, affected: 2 }, { id: ruleId, revision: 2, affected: 1 }]) {
      expect(() => parseChange({ result: "review", preview }, { action: "review_recovery", ...target }, current)).toThrow();
    }
    expect(() => parseChange({ result: "withdrawal", effective: true }, { action: "check_withdrawal", ...target }, current))
      .toThrow();
  });

  it("discards a late reply even if the request implementation ignores cancellation", async () => {
    const controller = new AbortController();
    const scope: Scope = { id: project, organization: profile, bindingKeyId: "test", start: vi.fn(), request: vi.fn(),
      directory: vi.fn().mockResolvedValue({ status: 200, value: status, etag: null }) };
    const result = loadDirectory(scope, controller.signal);
    const mutation = changeDirectory(scope, controller.signal, current, { action: "pull" });
    controller.abort();
    await expect(result).rejects.toMatchObject({ name: "AbortError" });
    await expect(mutation).rejects.toMatchObject({ name: "AbortError" });
    expect(scope.directory).toHaveBeenCalledTimes(2);
  });
});
