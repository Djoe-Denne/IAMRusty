import { afterEach, describe, expect, it, vi } from "vitest";
import { browserSignIn } from "./browserClient";

const mocks = vi.hoisted(() => ({ create: vi.fn(), restore: vi.fn(), discard: vi.fn(), proof: vi.fn() }));
vi.mock("./browserKey", () => ({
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
  vi.stubGlobal("window", { location: { origin: "https://oodhive.example" } });
  mocks.create.mockResolvedValue(binding);
  mocks.restore.mockResolvedValue(binding);
  mocks.discard.mockResolvedValue(undefined);
  mocks.proof.mockResolvedValue("synthetic-proof");
  const fetch = vi.fn<typeof globalThis.fetch>();
  vi.stubGlobal("fetch", fetch);
  return fetch;
}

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

  it("passes the composed operation deadline into initial key creation", async () => {
    setup();
    const deadline = new AbortController();
    vi.spyOn(AbortSignal, "timeout").mockReturnValue(deadline.signal);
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
    const caught = result.then(() => false, (error: unknown) => error === deadline.signal.reason);
    await entered;
    deadline.abort();
    expect(await caught).toBe(true);
    expect(mocks.discard).not.toHaveBeenCalled();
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
