import { afterEach, describe, expect, it, vi } from "vitest";
import { browserBinding, newBrowserBinding } from "./browserKey";

// A deliberately small transaction scheduler, not browser persistence evidence.
// Writes are staged until commit; abort rolls them back. Gates target the two
// sides of a commit without retaining actual key material in test diagnostics.
class RequestFixture {
  result: unknown;
  onsuccess: (() => void) | null = null;
  constructor(value: unknown) { this.result = value; }
}

class StorageFixture {
  records = new Map<string, unknown>();
  holdOpen = false;
  holdWrite = false;
  holdRead = false;
  opens = 0;
  closes = 0;
  private releases: (() => void)[] = [];
  private wake = () => {};
  readonly blocked = new Promise<void>((resolve) => { this.wake = resolve; });

  gate(action: () => void, hold: boolean) {
    if (hold) { this.releases.push(action); this.wake(); }
    else queueMicrotask(action);
  }
  release() { for (const action of this.releases.splice(0)) action(); }
  open = () => {
    this.opens += 1;
    const request = new RequestFixture({
      transaction: () => new TransactionFixture(this),
      close: () => { this.closes += 1; },
    });
    const hold = this.holdOpen;
    this.holdOpen = false;
    this.gate(() => { request.onsuccess?.(); }, hold);
    return request;
  };
}

class TransactionFixture {
  oncomplete: (() => void) | null = null;
  onabort: (() => void) | null = null;
  onerror: (() => void) | null = null;
  private done = false;
  private writes = new Map<string, unknown>();
  private deletions = new Set<string>();
  constructor(private fixture: StorageFixture) {}
  abort() {
    if (this.done) throw new DOMException("Finished fixture transaction", "InvalidStateError");
    this.done = true;
    queueMicrotask(() => { this.onabort?.(); });
  }
  private complete = () => {
    if (this.done) return;
    this.done = true;
    for (const key of this.deletions) this.fixture.records.delete(key);
    for (const [key, value] of this.writes) this.fixture.records.set(key, structuredClone(value));
    this.oncomplete?.();
  };
  objectStore() {
    return {
      get: (key: string) => {
        const request = new RequestFixture(this.fixture.records.get(key));
        this.fixture.gate(() => {
          if (this.done) return;
          request.onsuccess?.();
          this.complete();
        }, this.fixture.holdRead);
        return request;
      },
      delete: (key: string) => {
        this.deletions.add(key);
        queueMicrotask(this.complete);
      },
      add: (value: unknown, key: string) => {
        const request = new RequestFixture(undefined);
        queueMicrotask(() => {
          if (this.done) return;
          if (this.fixture.records.has(key)) { this.abort(); return; }
          this.writes.set(key, value);
          request.onsuccess?.();
        });
        return request;
      },
      openCursor: () => {
        const request = new RequestFixture(null);
        const rows = [...this.fixture.records.entries()];
        let index = 0;
        const next = () => {
          if (this.done) return;
          const row = rows[index++];
          request.result = row ? {
            value: row[1],
            delete: () => { this.deletions.add(row[0]); },
            continue: () => { queueMicrotask(next); },
          } : null;
          request.onsuccess?.();
          if (!row) this.fixture.gate(this.complete, this.fixture.holdWrite);
        };
        queueMicrotask(next);
        return request;
      },
    };
  }
}

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

function setup() {
  const storage = new StorageFixture();
  vi.stubGlobal("isSecureContext", true);
  vi.stubGlobal("indexedDB", { open: storage.open });
  return storage;
}

function cancelledResult(signal: AbortSignal) {
  return newBrowserBinding(signal).then(() => false, (error: unknown) => error === signal.reason);
}

describe("initial browser signer cancellation before any HTTP challenge", () => {
  it("can still create and restore a signer when the operation is not cancelled", async () => {
    const storage = setup();
    const created = await newBrowserBinding(new AbortController().signal);
    const restored = await browserBinding(created.keyId, new AbortController().signal);
    expect(restored.keyId).toBe(created.keyId);
    expect(storage.records.size).toBe(1);
  });

  it("does not open storage for an already-aborted operation", async () => {
    const storage = setup();
    const controller = new AbortController();
    controller.abort();
    expect(await cancelledResult(controller.signal)).toBe(true);
    expect(storage.opens).toBe(0);
    expect(storage.records.size).toBe(0);
  });

  it("closes a delayed database open after cancellation without scheduling a write", async () => {
    const storage = setup();
    storage.holdOpen = true;
    const controller = new AbortController();
    const result = cancelledResult(controller.signal);
    await storage.blocked;
    controller.abort();
    storage.release();
    expect(await result).toBe(true);
    expect(storage.records.size).toBe(0);
    expect(storage.closes).toBeGreaterThan(0);
  });

  it("aborts a delayed write transaction so it cannot commit an unused key", async () => {
    const storage = setup();
    storage.holdWrite = true;
    const controller = new AbortController();
    const result = cancelledResult(controller.signal);
    await storage.blocked;
    controller.abort();
    storage.release();
    expect(await result).toBe(true);
    expect(storage.records.size).toBe(0);
  });

  it("reclaims only the fresh committed key if cancellation occurs before restoration finishes", async () => {
    const storage = setup();
    storage.records.set("unrelated", { marker: "retained" });
    storage.holdRead = true;
    const controller = new AbortController();
    const result = cancelledResult(controller.signal);
    await storage.blocked;
    expect(storage.records.size).toBe(2);
    controller.abort();
    storage.release();
    expect(await result).toBe(true);
    expect(storage.records.size).toBe(1);
    expect(storage.records.get("unrelated")).toEqual({ marker: "retained" });
  });

  it("rechecks cancellation after a crypto probe before returning the persisted signer", async () => {
    const storage = setup();
    const controller = new AbortController();
    const sign = crypto.subtle.sign.bind(crypto.subtle);
    vi.spyOn(crypto.subtle, "sign").mockImplementation(async (algorithm, key, data) => {
      const signature = await sign(algorithm, key, data);
      controller.abort();
      return signature;
    });
    expect(await cancelledResult(controller.signal)).toBe(true);
    expect(storage.records.size).toBe(0);
  });

  it("never deletes a retained signer when its restoration is cancelled", async () => {
    const storage = setup();
    const created = await newBrowserBinding();
    storage.holdRead = true;
    const controller = new AbortController();
    const result = browserBinding(created.keyId, controller.signal)
      .then(() => false, (error: unknown) => error === controller.signal.reason);
    await storage.blocked;
    controller.abort();
    storage.release();
    expect(await result).toBe(true);
    expect(storage.records.size).toBe(1);
  });

  it("does not claim or delete an existing row if adding a candidate fails", async () => {
    const storage = setup();
    const created = await newBrowserBinding();
    // Controlled repeated-key source to exercise the add/ownership failure,
    // not a claim that normal WebCrypto random generation repeats signers.
    vi.spyOn(crypto.subtle, "generateKey").mockResolvedValue(created.pair);
    await expect(newBrowserBinding()).rejects.toThrow("browser_binding_unavailable");
    expect(storage.records.size).toBe(1);
    const retained = await browserBinding(created.keyId);
    expect(retained.keyId).toBe(created.keyId);
  });

  it("rejects with BindingUnavailable when transaction work throws synchronously", async () => {
    vi.stubGlobal("isSecureContext", true);
    vi.stubGlobal("indexedDB", {
      open: () => {
        const request = new RequestFixture({
          transaction: () => ({
            abort: () => {},
            objectStore: () => { throw new Error("boom"); },
          }),
          close: () => {},
        });
        queueMicrotask(() => { request.onsuccess?.(); });
        return request;
      },
    });
    await expect(browserBinding("A".repeat(43))).rejects.toThrow("browser_binding_unavailable");
  });
});
