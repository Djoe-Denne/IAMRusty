import { describe, expect, it } from "vitest";
import {
  createdOrganization, keyVersion, protectionReport, publicName, publicSlug, receipt, type Change, type Creation,
} from "./contract";

const organization = "7f078991-da14-4361-a6ee-aef89875b287";
const actor = "f4290fef-bf35-41c4-b066-406adf751d5b";
const reference = "177cd54d-f7ac-41dd-90cc-bfd0bba24254";
const id = "46fa6707-d1f4-4ca7-8154-e8154aba178f";
const at = "2026-12-20T01:03:02.271945Z";
const creation: Creation = { name: "Atelier", slug: "atelier", protection: { mode: "enterprise", intent: id } };
const created = {
  id: organization, name: "Atelier", slug: "atelier", settings: { visibility: "Private", protection: "enterprise" },
  owner_user_id: actor, description: null, avatar_url: null, member_count: 0, role_count: 0,
  user_role: null, is_owner: true, archived: false, created_at: at, updated_at: at,
};
const dependency = { version: 1, live: 5, historical: 1, backups: 7, destroyed: false };
const snapshot = { id, created_at: at, records: 6, verified_at: null, remaining: 0, lost: 0 };
const observed = { at, operation: "backup", outcome: "passed", reference, version: 1 };
const active = {
  organization, mode: "enterprise", generation: 3, phase: "ready", reference, version: 1, verified_at: at,
  last_outcome: "passed", dependencies: [dependency], history: [observed], snapshots: [snapshot],
};

describe("organization and protection receipts", () => {
  it("limits the public fields in bytes and accepts only exact owner, visibility and mode", () => {
    expect(publicName("é".repeat(127) + "a")).toBe(true);
    for (const name of ["", " a", "é".repeat(128), "a\u0000b", "abc\u202eabc"]) expect(publicName(name)).toBe(false);
    expect(publicSlug("a-1")).toBe(true);
    for (const slug of ["", "-a", "foo-", "a--b", "a/b", "a".repeat(101)]) expect(publicSlug(slug)).toBe(false);
    expect(createdOrganization(created, actor, creation)).toBe(organization);
    const reversed = Object.fromEntries(Object.entries(created).reverse());
    expect(createdOrganization(reversed, actor, creation)).toBe(organization);
    for (const mismatch of [
      { id: "" }, { slug: "changed" }, { name: "changed" }, { owner_user_id: id }, { is_owner: false },
      { archived: true },
      { settings: { ...created.settings, protection: "dedicated" } }, { settings: { ...created.settings, visibility: "Public" } },
      { settings: { protection: "enterprise", visibility_label: "Private" } },
      { avatar_url: "unexpected" }, { role_count: -1 }, { extra: "unexpected" }, { updated_at: "invalid" },
    ]) expect(() => createdOrganization({ ...created, ...mismatch }, actor, creation)).toThrow();
  });

  it("requires a coherent audit entry, private binding and complete inventory before presenting actions", () => {
    expect(protectionReport(active, organization)).toEqual(active);
    expect(keyVersion(2147483647)).toBe(true);
    for (const version of [2147483648, 0, -1, 0.1, "1"]) expect(keyVersion(version)).toBe(false);
    for (const bad of [
      null, { ...active, organization: id }, { ...active, generation: 2 ** 53 }, { ...active, mode: "toString" },
      { ...active, phase: "__proto__" }, { ...active, reference: null }, { ...active, verified_at: null },
      { ...active, version: 2 }, { ...active, phase: "setup_required" }, { ...active, last_outcome: "unknown" },
      { ...active, history: [] }, { ...active, history: Array<unknown>(33).fill(observed) },
      { ...active, history: [{ ...observed, operation: "unknown" }] },
      { ...active, history: [{ ...observed, token: "unexpected" }] },
      { ...active, history: [{ ...observed, at: "today" }] }, { ...active, history: [{ ...observed, reference: id }] },
      { ...active, history: [{ ...observed, outcome: "denied" }] },
      { ...active, dependencies: [dependency, dependency] },
      { ...active, dependencies: [{ ...dependency, version: 2 }] },
      { ...active, dependencies: [{ ...dependency, backups: 6 }] },
      { ...active, dependencies: [{ ...dependency, historical: -1 }] },
      { ...active, dependencies: [{ ...dependency, live: "5" }] },
      { ...active, dependencies: [{ ...dependency, destroyed: 1 }] },
      { ...active, snapshots: [snapshot, snapshot] }, { ...active, snapshots: [{ ...snapshot, records: 65 }] },
      { ...active, snapshots: [{ ...snapshot, verified_at: "never" }] }, { ...active, snapshots: null },
      { ...active, snapshots: [{ ...snapshot, remaining: 1 }] },
      { ...active, snapshots: [{ ...snapshot, remaining: 8 }] },
      { ...active, snapshots: [{ ...snapshot, lost: 1 }] },
      { ...active, snapshots: [{ ...snapshot, lost: -1 }] },
      { ...active, snapshots: [{ ...snapshot, lost: 7, verified_at: at }], dependencies: [{ ...dependency, destroyed: true }] },
    ]) expect(() => protectionReport(bad, organization)).toThrow();
  });

  it("binds a mutation to the reviewed generation and the exact operation, key and snapshot", () => {
    const previous = protectionReport(active, organization);
    const next = { ...active, generation: 4, snapshots: [{ ...snapshot, remaining: 7 }],
      history: [{ ...observed, operation: "rotate", version: 2 }], version: 2 };
    const rotate: Change = { action: "rotate", version: 2 };
    expect(receipt(next, previous, rotate).version).toBe(2);
    for (const bad of [
      { ...next, generation: 3 }, { ...next, generation: 5 }, { ...next, mode: "shared" },
      { ...next, reference: id, history: [{ ...observed, operation: "rotate", reference: id, version: 2 }] },
      { ...next, phase: "withdrawn" },
    ]) expect(() => receipt(bad, previous, rotate)).toThrow();
    expect(() => receipt(next, previous, { action: "rotate", version: 3 })).toThrow();
    expect(() => receipt(next, previous, { action: "advance" })).toThrow();
    const failed = { ...active, generation: 4, last_outcome: "binding_required",
      history: [{ ...observed, operation: "verify", outcome: "binding_required" }] };
    expect(receipt(failed, previous, { action: "verify", reference: id }).reference).toBe(reference);
    expect(() => receipt({ ...failed, reference: id,
      history: [{ ...observed, operation: "verify", outcome: "binding_required", reference: id }] },
    previous, { action: "verify", reference: id })).toThrow();
    const test = { ...active, generation: 4, history: [{ ...observed, operation: "check_backup" }] };
    expect(() => receipt(test, previous, { action: "check_backup", snapshot: id })).toThrow();
    const verified = { ...test, snapshots: [{ ...snapshot, verified_at: at }] };
    expect(() => receipt(verified, previous, { action: "check_backup", snapshot: actor })).toThrow();
    expect(receipt(verified, previous, { action: "check_backup", snapshot: id }).snapshots[0]?.verified_at).toBe(at);
  });
});
