import { describe, expect, it, vi } from "vitest";
import {
  computePayloadHash,
  executeWithStepUpReplay,
  isMutatingMethod,
  parseStepUpRequired,
  STEP_UP_REQUIRED_CODE,
} from "./dpopPayload";

describe("STORY-039.01 mutating DPoP payload_hash and step-up replay", () => {
  it("computes deterministic base64url SHA-256 digests and detects 1-byte tampering", async () => {
    const original = JSON.stringify({ visibility: "public" });
    const tampered = JSON.stringify({ visibility: "private" });
    const hash1 = await computePayloadHash(original);
    const hash2 = await computePayloadHash(original);
    const hashTampered = await computePayloadHash(tampered);

    expect(hash1).toBe(hash2);
    expect(hash1).toMatch(/^[A-Za-z0-9_-]{43}$/);
    expect(hashTampered).not.toBe(hash1);
    expect(await computePayloadHash(new TextEncoder().encode(original))).toBe(hash1);
  });

  it("classifies mutating vs read methods accurately", () => {
    expect(isMutatingMethod("POST")).toBe(true);
    expect(isMutatingMethod("PUT")).toBe(true);
    expect(isMutatingMethod("PATCH")).toBe(true);
    expect(isMutatingMethod("DELETE")).toBe(true);
    expect(isMutatingMethod("GET")).toBe(false);
    expect(isMutatingMethod("HEAD")).toBe(false);
  });

  it("detects 403 step_up_required and replays the exact mutation once after verification", async () => {
    expect(parseStepUpRequired(403, { error_code: STEP_UP_REQUIRED_CODE, action: "make_project_public", max_age_secs: 300 }))
      .toEqual({ error_code: STEP_UP_REQUIRED_CODE, action: "make_project_public", max_age_secs: 300 });
    expect(parseStepUpRequired(403, { error_code: "forbidden" })).toBeNull();
    expect(parseStepUpRequired(200, { error_code: STEP_UP_REQUIRED_CODE })).toBeNull();

    const formPayload = { projectId: "proj-1", visibility: "public" };
    let calls = 0;
    const runMutation = vi.fn(() => {
      calls += 1;
      if (calls === 1) {
        return Promise.resolve({
          status: 403,
          body: { error: { error_code: STEP_UP_REQUIRED_CODE, action: "make_project_public", max_age_secs: 300 } },
        });
      }
      return Promise.resolve({ status: 200, body: { ok: true }, value: formPayload });
    });
    const requestStepUp = vi.fn(() => Promise.resolve(true));

    const outcome = await executeWithStepUpReplay(runMutation, requestStepUp);
    expect(outcome.replayed).toBe(true);
    expect(outcome.status).toBe(200);
    expect(outcome.value).toEqual(formPayload);
    expect(runMutation).toHaveBeenCalledTimes(2);
    expect(requestStepUp).toHaveBeenCalledTimes(1);

    // Defaults and bounds clamping on malformed/minimal challenges.
    expect(parseStepUpRequired(403, { code: STEP_UP_REQUIRED_CODE, max_age_secs: 0 }))
      .toEqual({ error_code: STEP_UP_REQUIRED_CODE, action: "sensitive_action", max_age_secs: 300 });
    expect(parseStepUpRequired(403, { error_code: STEP_UP_REQUIRED_CODE, action: 42, max_age_secs: 9999 }))
      .toEqual({ error_code: STEP_UP_REQUIRED_CODE, action: "sensitive_action", max_age_secs: 300 });
    expect(parseStepUpRequired(403, "not-an-object")).toBeNull();

    // Non-403 mutation passes through without prompting step-up.
    const okStepUp = vi.fn(() => Promise.resolve(true));
    const direct = await executeWithStepUpReplay(
      () => Promise.resolve({ status: 200, body: { ok: true }, value: "done" }),
      okStepUp,
    );
    expect(direct).toEqual({ status: 200, body: { ok: true }, value: "done", replayed: false });
    expect(okStepUp).not.toHaveBeenCalled();

    // Cancelled step-up does not replay the mutation.
    const cancelRun = vi.fn(() => Promise.resolve({
      status: 403,
      body: { error_code: STEP_UP_REQUIRED_CODE, action: "delete_project", max_age_secs: 120 },
    }));
    const cancelled = await executeWithStepUpReplay(cancelRun, () => Promise.resolve(false));
    expect(cancelled.replayed).toBe(false);
    expect(cancelRun).toHaveBeenCalledTimes(1);
  });
});
