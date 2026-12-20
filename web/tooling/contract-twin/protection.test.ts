import { describe, expect, it } from "vitest";
import { createdOrganization, protectionReport, receipt, type Creation } from "../../src/features/work-admin/protection/contract";
import { TwinProtection } from "./protection.ts";

const actor = "61cf918a-419e-48dd-9b25-2c8321f06e90";
const other = "7e357ee4-0916-470b-a38b-98b7fc44b4d2";
const key = "177cd54d-f7ac-41dd-90cc-bfd0bba24254";
const snapshot = "42d3c9b5-ca7b-460c-9e48-a7e93de6fecb";

describe("Stateful Contract Twin: organization protection", () => {
  for (const mode of ["shared", "dedicated", "enterprise"] as const) {
    it(`binds ${mode} creation to one actor and keeps setup separate from active protection`, () => {
      const state = new TwinProtection();
      const choice: Creation = { name: "Test", slug: "org-test", protection: { mode, intent: other } };
      expect(state.create(actor, { ...choice, secret: "unexpected" }).status).toBe(400);
      expect(state.create(actor, { name: "Test", slug: "org-test" }).status).toBe(400);
      const first = state.create(actor, choice);
      expect(first.status).toBe(200);
      if (!("body" in first)) throw new Error("Missing creation receipt");
      const id = createdOrganization(first.body, actor, choice);
      expect(state.create(actor, choice)).toEqual(first);
      expect(state.create(other, choice).status).toBe(409);
      expect(state.create(actor, { ...choice, name: "Changed" }).status).toBe(409);
      expect(state.create(actor, { ...choice, protection: { mode, intent: key } }).status).toBe(409);
      expect(state.dispatch(other, id, "GET", undefined).status).toBe(403);
      expect(state.dispatch(other, id, "POST", { action: "verify", generation: 1 }).status).toBe(403);
      const read = () => {
        const reply = state.dispatch(actor, id, "GET", undefined);
        if (!("body" in reply)) throw new Error("Missing report");
        return protectionReport(reply.body, id);
      };
      const change = (body: unknown) => state.dispatch(actor, id, "POST", body);
      expect(read().phase).toBe("setup_required");
      expect(change({ action: "backup", generation: 1, snapshot }).status).toBe(409);
      expect(change({ action: "verify", generation: 1, key: "unexpected" }).status).toBe(400);
      const verify = { action: "verify" as const, ...(mode === "enterprise" ? { reference: key } : {}) };
      const previous = read();
      expect(change({ ...verify, generation: 1 }).status).toBe(200);
      const current = receipt(read(), previous, verify);
      expect(current).toMatchObject({ phase: "ready", version: 1, mode, generation: 2 });
      expect(change({ action: "withdraw", generation: 1 }).status).toBe(409);
      expect(change({ action: "verify", generation: 2, reference: other }).status).toBe(200);
      expect(read()).toMatchObject({ phase: "ready", last_outcome: "binding_required", reference: current.reference });
      expect(change({ action: "rotate", generation: 3, version: 3 }).status).toBe(200);
      expect(read()).toMatchObject({ last_outcome: "conflict", version: 1 });
      expect(change({ action: "withdraw", generation: 4 }).status).toBe(200);
      expect(change({ action: "verify", generation: 5 }).status).toBe(409);
      expect(change({ action: "check_backup", generation: 5, snapshot }).status).toBe(409);
      expect(read().phase).toBe("withdrawn");
      expect(change({ action: "restore", generation: 5 }).status).toBe(200);
      expect(read().phase).toBe("ready");
    });
  }
});
