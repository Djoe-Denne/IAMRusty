import { afterEach, describe, expect, it, vi } from "vitest";
import { recoverPassword } from "./passwordRecoveryClient";

function jsonResponse(status: number, body: unknown) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  });
}

afterEach(() => {
  vi.restoreAllMocks();
});

describe("recoverPassword", () => {
  it("handles successful request, validate, and confirm responses", async () => {
    vi.spyOn(globalThis, "fetch")
      .mockResolvedValueOnce(jsonResponse(200, { message: "sent" }))
      .mockResolvedValueOnce(jsonResponse(200, { valid: true }))
      .mockResolvedValueOnce(jsonResponse(200, { valid: false }))
      .mockResolvedValueOnce(jsonResponse(200, { message: "updated" }));

    const signal = new AbortController().signal;
    expect(await recoverPassword("request", { email: "a@example.test" }, signal)).toBe("ok");
    expect(await recoverPassword("validate", { token: "tok" }, signal)).toBe("ok");
    expect(await recoverPassword("validate", { token: "tok" }, signal)).toBe("unavailable");
    expect(await recoverPassword("confirm", { token: "tok", new_password: "Password123!" }, signal)).toBe("ok");
  });

  it("maps throttled, invalid-input, invalid-link, and unavailable refusals", async () => {
    vi.spyOn(globalThis, "fetch")
      .mockResolvedValueOnce(new Response("", { status: 429 }))
      .mockResolvedValueOnce(jsonResponse(422, { error: { error_code: "invalid_email_format", message: "bad", status: 422 } }))
      .mockResolvedValueOnce(jsonResponse(400, { error: { error_code: "token_expired", message: "expired", status: 400 } }))
      .mockResolvedValueOnce(jsonResponse(422, { error: { error_code: "invalid_reset_token_length", message: "len", status: 422 } }))
      .mockResolvedValueOnce(jsonResponse(400, { error: { error_code: "validation_failed", message: "bad", status: 400 } }))
      .mockResolvedValueOnce(jsonResponse(422, { error: { error_code: "password_too_short", message: "short", status: 422 } }))
      .mockResolvedValueOnce(jsonResponse(500, { error: { error_code: "internal", message: "err", status: 500 } }))
      .mockResolvedValueOnce(jsonResponse(400, { error: { error_code: "token_expired", message: "mismatch", status: 422 } }))
      .mockResolvedValueOnce(new Response("not-json", { status: 502 }));

    const signal = new AbortController().signal;
    expect(await recoverPassword("request", { email: "a@example.test" }, signal)).toBe("throttled");
    expect(await recoverPassword("request", { email: "bad" }, signal)).toBe("invalid-input");
    expect(await recoverPassword("validate", { token: "old" }, signal)).toBe("invalid-link");
    expect(await recoverPassword("confirm", { token: "x", new_password: "Password1!" }, signal)).toBe("invalid-link");
    expect(await recoverPassword("confirm", { token: "ok", new_password: "short" }, signal)).toBe("invalid-input");
    expect(await recoverPassword("confirm", { token: "ok", new_password: "short" }, signal)).toBe("invalid-input");
    expect(await recoverPassword("confirm", { token: "ok", new_password: "Password1!" }, signal)).toBe("unavailable");
    expect(await recoverPassword("validate", { token: "old" }, signal)).toBe("unavailable");
    expect(await recoverPassword("request", { email: "a@example.test" }, signal)).toBe("unavailable");
  });

  it("rethrows abort errors when the caller cancels", async () => {
    const controller = new AbortController();
    const abortReason = new DOMException("Cancelled", "AbortError");
    vi.spyOn(globalThis, "fetch").mockImplementation(() => {
      controller.abort(abortReason);
      return Promise.reject(abortReason);
    });
    await expect(recoverPassword("request", { email: "a@example.test" }, controller.signal))
      .rejects.toThrow("Cancelled");
  });
});
