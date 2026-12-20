import { afterEach, describe, expect, it, vi } from "vitest";
import { parseDetail, parseList, parseReceipt, restorable, validLabel } from "./contract";
import { mutate, outstanding, readTest, recover, testKey, type Scope, type Transport } from "./administration";

const connection = "1ccace87-e477-466c-9035-c258c1a6a8c9";
const organization = "411f557d-db31-47c6-8ca1-b34a98492f28";
const operation = "044c2c74-48e8-44a7-868b-42879cfe4a9a";
const revision = {
  revision: 1, generation: 1, version: 4, test_status: "untested", state: "enabled",
  configuration_version: 2, active_revision: 1, at: 1797225600,
};
const detail = {
  ...revision, version: 5, revision: 2, label: "Annuaire", connection_id: connection,
  registration_id: operation, configuration_versions: [2, 3], history: [revision],
};
const actor = { id: operation, bindingKeyId: "x".repeat(43) };

function fixture() {
  const saved = new Map<string, string>();
  vi.stubGlobal("sessionStorage", {
    setItem: (key: string, value: string) => saved.set(key, value),
    getItem: (key: string) => saved.get(key) ?? null,
    removeItem: (key: string) => saved.delete(key),
  });
  const request = vi.fn<Transport["request"]>();
const scope: Scope = { ...actor, organization, request, start: vi.fn<Transport["start"]>(), directory: vi.fn() };
  return { saved, scope, request, signal: new AbortController().signal };
}

afterEach(() => { vi.unstubAllGlobals(); });

describe("organization administration", () => {
  it("only offers deployed versions and previously activated, older revisions", () => {
    const parsed = parseDetail({ ...detail, history: [
      { ...revision, state: "inactive", active_revision: null },
      revision, { ...revision, version: 5, revision: 2 },
    ] }, '"5"', connection);
    expect(restorable(parsed)).toEqual([1]);
    expect(restorable({ ...parsed, configuration_versions: [3] })).toEqual([]);
    expect(() => parseDetail({ ...detail, configuration_versions: ["3"] }, '"5"', connection)).toThrow();
    expect(() => parseDetail(detail, 'W/"5"', connection)).toThrow();
    expect(() => parseDetail(detail, '"4"', connection)).toThrow();
    expect(() => parseDetail(detail, '"5"', operation)).toThrow();
  });

  it("rejects untrusted selectors, invalid defaults and byte-overlong labels", () => {
    const choice = { registration_id: operation, protocol: "ldap", default_version: 2, configuration_versions: [1] };
    expect(() => parseList({ connections: [], registrations: [choice] })).toThrow();
    const ad = { ...choice, protocol: "ad", default_version: 1 };
    expect(parseList({ connections: [], registrations: [ad] }).registrations[0]?.protocol).toBe("ad");
    expect(() => parseList({ connections: [], registrations: [{ ...ad, protocol: "unregistered" }] })).toThrow();
    expect(() => parseList({ connections: [{ ...detail, connection_id: "../other" }], registrations: [] })).toThrow();
    expect(validLabel("é".repeat(64))).toBe(true);
    expect(validLabel("é".repeat(65))).toBe(false);
    expect(validLabel("Test\nprivé")).toBe(false);
  });

  it("does not mistake another operation, connection, version or fact for recovery", () => {
    const expected = { fact: "test_finished" as const, id: operation, connection, version: 5 };
    const receipt = { ...detail, fact: "test_finished", operation_id: operation, outcome: "Failed", version: 6 };
    expect(parseReceipt(receipt, '"6"', expected).status).toBe("failed");
    for (const patch of [{ operation_id: organization }, { connection_id: organization }, { fact: "enabled" },
      { version: 7 }, { outcome: "unknown" }]) {
      expect(() => parseReceipt({ ...receipt, ...patch }, '"6"', expected)).toThrow();
    }
  });

  it("correlates Test with the initiating account, tab storage and signer, never a URL parameter", () => {
    const pending = { ...actor, organization, connection, version: 6, test: operation, expires: 1900000000 };
    const raw = JSON.stringify(pending);
    expect(readTest(raw, actor, 1800000000)).toEqual(pending);
    expect(() => readTest(raw, { ...actor, id: connection }, 1800000000)).toThrow();
    expect(() => readTest(raw, { ...actor, bindingKeyId: "y".repeat(43) }, 1800000000)).toThrow();
    expect(() => readTest(raw, actor, pending.expires)).toThrow();
    expect(() => readTest(raw.replace(organization, "../other"), actor, 1800000000)).toThrow();
  });

  it("submits a redacted rollback with CAS, never replays it after a lost response", async () => {
    const { scope, request, signal } = fixture();
    request.mockRejectedValueOnce(new Error("lost"));
    await expect(mutate(scope, { fact: "rolled_back", version: 5, connection, body: { revision: 1 } }, signal))
      .rejects.toThrow("lost");
    const pending = outstanding(scope);
    if (!pending) throw new Error("Missing recovery selector");
    const base = `/hive/api/organizations/${organization}/work-connections`;
    expect(request).toHaveBeenCalledExactlyOnceWith(actor.bindingKeyId, `${base}/${connection}/rollback`,
      signal, { version: 5, id: pending.id, body: { revision: 1 } });
    expect(outstanding({ ...scope, organization: connection })).toBeNull();
    request.mockResolvedValueOnce({ status: 200, etag: '"6"', value: {
      fact: "rolled_back", operation_id: pending.id, connection_id: connection, version: 6,
    } });
    await expect(recover(scope, pending, signal)).resolves.toMatchObject({ connection });
    expect(request).toHaveBeenLastCalledWith(actor.bindingKeyId, `${base}/operations/${pending.id}`, signal, undefined);
    expect(request).toHaveBeenCalledTimes(2);
    expect(outstanding(scope)).toBeNull();
  });

  it("requires the same pending Test at Finish and reports failed verification without enabling", async () => {
    const { scope, request, signal, saved } = fixture();
    const pending = { ...actor, organization, connection, version: 6, test: operation, expires: 4102444800 };
    const change = { fact: "test_finished" as const, pending };
    saved.set(testKey, JSON.stringify({ ...pending, test: organization }));
    await expect(mutate(scope, change, signal)).rejects.toThrow();
    expect(request).not.toHaveBeenCalled();
    saved.set(testKey, JSON.stringify(pending));
    request.mockResolvedValueOnce({ status: 200, etag: '"7"', value: { status: "failed" } });
    await expect(mutate(scope, change, signal)).resolves.toMatchObject({ failed: true });
    expect(request).toHaveBeenCalledTimes(1);
    expect(saved.size).toBe(0);
  });

  it.each([
    {},
    { test: organization }, { id: connection }, { bindingKeyId: "y".repeat(43) }, { organization: connection },
    { connection: organization }, { version: 8 },
  ])("recovering a Finish clears only its original tab test: %o", async replacement => {
    const { scope, request, signal, saved } = fixture();
    const pending = { ...actor, organization, connection, version: 6, test: operation, expires: 4102444800 };
    saved.set(testKey, JSON.stringify(pending));
    request.mockRejectedValueOnce(new Error("lost"));
    await expect(mutate(scope, { fact: "test_finished", pending }, signal)).rejects.toThrow("lost");
    const journal = outstanding(scope);
    if (!journal) throw new Error("Missing recovery selector");
    const next = JSON.stringify({ ...pending, ...replacement });
    saved.set(testKey, next);
    request.mockResolvedValueOnce({ status: 200, etag: '"7"', value: {
      fact: "test_finished", operation_id: journal.id, connection_id: connection, version: 7, outcome: "Passed",
    } });
    await expect(recover(scope, journal, signal)).resolves.toMatchObject({ connection, failed: false });
    expect(outstanding(scope)).toBeNull();
    expect(saved.get(testKey)).toBe(Object.keys(replacement).length ? next : undefined);
  });

  it("reconciles reference issuance with the original identifier and expiry, not a second link", async () => {
    const { scope, request, signal, saved } = fixture();
    request.mockResolvedValueOnce({ status: 503, etag: null, value: null });
    await expect(mutate(scope, { fact: "issue", id: operation, expires: 4102444800 }, signal)).rejects.toThrow();
    const pending = outstanding(scope);
    if (!pending) throw new Error("Missing recovery selector");
    request.mockResolvedValueOnce({ status: 200, etag: null, value: { status: "already_issued", reference_id: operation } });
    const result = await recover(scope, pending, signal);
    expect(result.reference).toEqual({ id: operation, expires: 4102444800 });
    expect(request.mock.calls[0]).toEqual(request.mock.calls[1]);
    expect(saved.size).toBe(0);
  });
});
