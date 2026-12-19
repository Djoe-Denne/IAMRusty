import { afterEach, describe, expect, it, vi } from "vitest";
import { browserSignIn, prepareApp } from "./browserClient";
import { clearWorkLogin, selectedWorkLogin, selectWorkLogin } from "./browserKey";

const mocks = vi.hoisted(() => ({ create: vi.fn(), restore: vi.fn(), discard: vi.fn(), proof: vi.fn() }));
vi.mock("./browserKey", async (importOriginal) => ({
  ...await importOriginal<typeof import("./browserKey")>(),
  newBrowserBinding: mocks.create,
  browserBinding: mocks.restore,
  forgetBrowserBinding: mocks.discard,
  BindingUnavailable: class extends Error {},
}));
vi.mock("dpop", () => ({ generateProof: mocks.proof }));

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  vi.resetAllMocks();
});

const keyId = "b".repeat(43);
const binding = { keyId, publicJwk: { kty: "EC" }, pair: {} };
const challenge = { nonce: "a".repeat(43), key_id: keyId, server_time: 1_798_000_000, expires_in: 60 };

function setup() {
  vi.stubGlobal("navigator", { locks: { request: (_: string, _options: LockOptions, run: () => Promise<unknown>) => run() } });
  vi.stubGlobal("window", { location: { origin: "https://oodhive.example" } });
  mocks.create.mockResolvedValue(binding);
  mocks.restore.mockResolvedValue(binding);
  mocks.discard.mockResolvedValue(undefined);
  mocks.proof.mockResolvedValue("synthetic-proof");
  const fetch = vi.fn<typeof globalThis.fetch>();
  vi.stubGlobal("fetch", fetch);
  return fetch;
}

function workSetup() {
  const fetch = setup();
  const values = new Map<string, string>();
  const sessionStorage = {
    setItem: (name: string, value: string) => values.set(name, value),
    getItem: (name: string) => values.get(name) ?? null,
    removeItem: (name: string) => values.delete(name),
  };
  const localStorage = { setItem: vi.fn(), removeItem: vi.fn() };
  vi.stubGlobal("window", { location: { origin: "https://oodhive.example" }, sessionStorage, localStorage });
  const request = vi.fn(async (_name: string, options: LockOptions, run: () => Promise<unknown>) => {
    options.signal?.throwIfAborted();
    return await run();
  });
  vi.stubGlobal("navigator", { locks: { request } });
  return { fetch, values, request, localStorage };
}

describe("tab-local work login", () => {
  const provider = { authorization_url: "https://provider.example.invalid/" };

  it("does not publish an aborted bootstrap, then starts again with a fresh key", async () => {
    const { fetch, values, request } = workSetup();
    const controller = new AbortController();
    fetch.mockResolvedValueOnce(Response.json(challenge)).mockImplementationOnce(() => {
      controller.abort();
      return Promise.resolve(Response.json(provider));
    });
    await expect(browserSignIn("enterprise_start", {}, controller.signal)).rejects.toMatchObject({ name: "AbortError" });
    expect(values.size).toBe(0);
    expect(mocks.discard).not.toHaveBeenCalled();
    const next = "c".repeat(43);
    mocks.create.mockResolvedValueOnce({ ...binding, keyId: next });
    fetch.mockResolvedValueOnce(Response.json({ ...challenge, key_id: next })).mockResolvedValueOnce(Response.json(provider));
    await expect(browserSignIn("enterprise_start", {}, new AbortController().signal)).resolves.toMatchObject({ kind: "provider" });
    expect(request).toHaveBeenCalledTimes(2);
    expect(selectedWorkLogin()).toBe(next);
  });

  it("keeps the selection on invalid code and abandons only that attempt on conflict", async () => {
    const { fetch, values, request, localStorage } = workSetup();
    selectWorkLogin(keyId);
    const signal = new AbortController().signal;
    const verify = () => browserSignIn("mfa", { code: "111111" }, signal, false, "enterprise", keyId);
    fetch.mockResolvedValueOnce(Response.json(challenge))
      .mockResolvedValueOnce(Response.json({ error: { code: "invalid_code", message: "Invalid" } }, { status: 400 }))
      .mockResolvedValueOnce(Response.json({ ...challenge, nonce: "d".repeat(43) }))
      .mockResolvedValueOnce(Response.json({ error: { code: "flow_unavailable", message: "Expired" } }, { status: 409 }));
    await expect(verify()).rejects.toMatchObject({ code: "invalid_code" });
    expect(selectedWorkLogin()).toBe(keyId);
    await expect(verify()).rejects.toMatchObject({ code: "flow_unavailable" });
    expect(values.size).toBe(0);
    await expect(verify()).rejects.toMatchObject({ code: "flow_unavailable" });
    expect(fetch).toHaveBeenCalledTimes(4);
    for (const [, init] of fetch.mock.calls) {
      expect(new Headers(init?.headers).get("X-Oodhive-Login-Key")).toBe(keyId);
    }
    expect(request).not.toHaveBeenCalled();
    expect(localStorage.setItem).not.toHaveBeenCalled();
    expect(localStorage.removeItem).not.toHaveBeenCalled();
    expect(mocks.discard).not.toHaveBeenCalled();
  });

  it("refuses a different challenge key without restoring or signing for it", async () => {
    const { fetch } = workSetup();
    selectWorkLogin("d".repeat(43));
    fetch.mockResolvedValueOnce(Response.json(challenge));
    await expect(browserSignIn("complete", {}, new AbortController().signal, false, "enterprise")).rejects.toThrow();
    expect(fetch).toHaveBeenCalledTimes(1);
    expect(mocks.restore).not.toHaveBeenCalled();
    expect(mocks.proof).not.toHaveBeenCalled();
  });

  it("does not erase a newer selection when a stale work challenge is refused", async () => {
    const { fetch } = workSetup();
    selectWorkLogin(keyId);
    const newer = "d".repeat(43);
    fetch.mockImplementationOnce(() => {
      selectWorkLogin(newer);
      return Promise.resolve(Response.json({ error: { code: "flow_unavailable", message: "Expired" } }, { status: 409 }));
    });
    await expect(browserSignIn("complete", {}, new AbortController().signal, false, "enterprise"))
      .rejects.toMatchObject({ code: "flow_unavailable" });
    expect(fetch).toHaveBeenCalledTimes(1);
    expect(selectedWorkLogin()).toBe(newer);
    expect(mocks.discard).not.toHaveBeenCalled();
  });

  it("keeps an existing work selection out of ordinary GitHub continuation", async () => {
    const { fetch } = workSetup();
    const workKey = "d".repeat(43);
    selectWorkLogin(workKey);
    fetch.mockResolvedValueOnce(Response.json(challenge))
      .mockResolvedValueOnce(Response.json({ state: "mfa_required", method: "totp" }, { status: 202 }));
    await expect(browserSignIn("complete", {}, new AbortController().signal, false, "github"))
      .resolves.toEqual({ kind: "verification" });
    for (const [, init] of fetch.mock.calls) {
      expect(new Headers(init?.headers).has("X-Oodhive-Login-Key")).toBe(false);
    }
    expect(selectedWorkLogin()).toBe(workKey);
  });

  it("pins the original work key for MFA and recovery, including after a replacement and stale restart", async () => {
    const { fetch, localStorage } = workSetup();
    const signal = new AbortController().signal;
    selectWorkLogin(keyId);
    const newer = "d".repeat(43);
    selectWorkLogin(newer);
    await expect(browserSignIn("mfa", { code: "111111" }, signal, false, "enterprise", keyId))
      .rejects.toMatchObject({ code: "flow_unavailable" });
    await expect(prepareApp({ kind: "recover", source: "enterprise", keyId }, "synthetic", signal))
      .rejects.toMatchObject({ code: "flow_unavailable" });
    clearWorkLogin(keyId);
    expect(selectedWorkLogin()).toBe(newer);
    expect(fetch).not.toHaveBeenCalled();
    expect(localStorage.removeItem).not.toHaveBeenCalled();
    expect(mocks.discard).not.toHaveBeenCalled();
  });

  it("expires only the pending work selector, never the retained session signer", async () => {
    const { fetch, values, localStorage } = workSetup();
    const now = Date.now();
    selectWorkLogin(keyId);
    vi.spyOn(Date, "now").mockReturnValue(now + 11 * 60_000);
    await expect(browserSignIn("mfa", {}, new AbortController().signal, false, "enterprise", keyId))
      .rejects.toMatchObject({ code: "flow_unavailable" });
    expect(values.size).toBe(0);
    expect(fetch).not.toHaveBeenCalled();
    expect(localStorage.removeItem).not.toHaveBeenCalled();
    expect(mocks.discard).not.toHaveBeenCalled();
  });
});

describe("operation/key cancellation boundary", () => {
  it("reclaims a just-created key if cancellation wins before challenge dispatch", async () => {
    const fetch = setup();
    const controller = new AbortController();
    const reason = new DOMException("Synthetic cancellation", "AbortError");
    mocks.create.mockImplementation(() => { controller.abort(reason); return Promise.resolve(binding); });
    await expect(browserSignIn("password", {}, controller.signal)).rejects.toBe(reason);
    expect(fetch).not.toHaveBeenCalled();
    expect(mocks.discard).toHaveBeenCalledExactlyOnceWith(keyId);
  });

  it("passes the composed operation deadline into initial key creation and clears it on settlement", async () => {
    setup();
    vi.useFakeTimers();
    try {
      let markEntered = () => {};
      const entered = new Promise<void>((resolve) => { markEntered = resolve; });
      mocks.create.mockImplementation((signal?: AbortSignal) => {
        markEntered();
        return new Promise((resolve, reject) => {
          if (!signal) { resolve(binding); return; }
          signal.addEventListener("abort", () => {
            const reason: unknown = signal.reason;
            reject(reason instanceof Error ? reason : new DOMException("Synthetic deadline", "AbortError"));
          }, { once: true });
        });
      });
      const result = browserSignIn("password", {}, new AbortController().signal);
      const caught = result.then(
        () => "",
        (error: unknown) => (error instanceof DOMException ? error.name : ""),
      );
      await entered;
      await vi.advanceTimersByTimeAsync(5_000);
      expect(await caught).toBe("TimeoutError");
      expect(mocks.discard).not.toHaveBeenCalled();

      let observedSignal: AbortSignal | undefined;
      mocks.create.mockImplementationOnce((signal?: AbortSignal) => {
        observedSignal = signal;
        return Promise.reject(new DOMException("Synthetic failure", "AbortError"));
      });
      await expect(browserSignIn("password", {}, new AbortController().signal)).rejects.toThrow();
      await vi.advanceTimersByTimeAsync(10_000);
      expect(observedSignal?.aborted).toBe(false);
    } finally {
      vi.useRealTimers();
    }
  });

  it("does not reclaim when challenge dispatch has an uncertain transport outcome", async () => {
    const fetch = setup();
    const controller = new AbortController();
    const reason = new DOMException("Synthetic cancellation", "AbortError");
    fetch.mockImplementation(() => { controller.abort(reason); return Promise.reject(reason); });
    await expect(browserSignIn("password", {}, controller.signal)).rejects.toBe(reason);
    expect(fetch).toHaveBeenCalledTimes(1);
    expect(mocks.discard).not.toHaveBeenCalled();
  });

  it("retains a challenged key if cancellation occurs during proof generation", async () => {
    const fetch = setup().mockResolvedValueOnce(Response.json(challenge));
    const controller = new AbortController();
    const reason = new DOMException("Synthetic cancellation", "AbortError");
    mocks.proof.mockImplementation(() => { controller.abort(reason); return Promise.resolve("synthetic-proof"); });
    await expect(browserSignIn("password", {}, controller.signal)).rejects.toBe(reason);
    expect(fetch).toHaveBeenCalledTimes(1);
    expect(mocks.discard).not.toHaveBeenCalled();
  });

  it("passes cancellation to exact-key restoration without deleting a retained signer", async () => {
    setup().mockResolvedValueOnce(Response.json(challenge));
    const controller = new AbortController();
    const reason = new DOMException("Synthetic cancellation", "AbortError");
    mocks.restore.mockImplementation((_key: string, signal?: AbortSignal) => {
      expect(signal).toBeInstanceOf(AbortSignal);
      controller.abort(reason);
      signal?.throwIfAborted();
      return Promise.resolve(binding);
    });
    await expect(browserSignIn("complete", {}, controller.signal)).rejects.toBe(reason);
    expect(mocks.discard).not.toHaveBeenCalled();
  });
});
