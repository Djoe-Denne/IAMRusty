import { calculateThumbprint, generateKeyPair, type KeyPair } from "dpop";

export class BindingUnavailable extends Error {
  constructor() {
    super("browser_binding_unavailable");
  }
}

type KeyMaterial = { privateKey: CryptoKey; publicJwk: JsonWebKey; keyId: string };
type StoredBinding = KeyMaterial & { retainUntil: number };
export type BrowserBinding = { pair: KeyPair; publicJwk: JsonWebKey; keyId: string };
const databaseName = "oodhive-browser-binding";
const storeName = "keys";
// 24 hours covers the 10-minute pending flow plus the full 12-hour session.
// Capacity refuses new attempts; it never evicts an unexpired retained signer.
const retentionMs = 24 * 60 * 60 * 1_000;
const maximumKeys = 128;
const publicIdentifier = /^[A-Za-z0-9_-]{43}$/;
const workLoginKey = "oodhive-enterprise-login-key";

// Only the pending public thumbprint follows this tab through the redirect.
// The signer stays in IndexedDB and session restoration still follows IAM.
export function selectWorkLogin(keyId: string): void {
  if (!publicIdentifier.test(keyId)) throw new BindingUnavailable();
  try {
    window.sessionStorage.setItem(workLoginKey, JSON.stringify({ keyId, expires: Date.now() + 10 * 60_000 }));
  } catch {
    throw new BindingUnavailable();
  }
}

function pendingWorkLogin() {
  try {
    const raw = window.sessionStorage.getItem(workLoginKey);
    if (!raw) return;
    const value: unknown = JSON.parse(raw);
    if (!isRecord(value) || typeof value.keyId !== "string" || !publicIdentifier.test(value.keyId)
      || typeof value.expires !== "number" || !Number.isSafeInteger(value.expires)) return;
    return { keyId: value.keyId, expires: value.expires };
  } catch {
    throw new BindingUnavailable();
  }
}

export function selectedWorkLogin(): string | undefined {
  const pending = pendingWorkLogin();
  if (!pending) return;
  if (pending.expires > Date.now()) return pending.keyId;
  clearWorkLogin(pending.keyId);
  return undefined;
}

export function clearWorkLogin(keyId: string): void {
  try {
    if (pendingWorkLogin()?.keyId === keyId) {
      window.sessionStorage.removeItem(workLoginKey);
    }
  } catch { /* IAM consumes the attempt; never discard a possibly established signer. */ }
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function isKeyMaterial(value: unknown): value is KeyMaterial {
  return isRecord(value)
    && value.privateKey instanceof CryptoKey
    && typeof value.keyId === "string" && publicIdentifier.test(value.keyId)
    && isRecord(value.publicJwk)
    && value.publicJwk.kty === "EC" && value.publicJwk.crv === "P-256"
    && typeof value.publicJwk.x === "string" && typeof value.publicJwk.y === "string"
    && !("d" in value.publicJwk);
}

function isStoredBinding(value: unknown): value is StoredBinding {
  return isKeyMaterial(value) && "retainUntil" in value
    && typeof value.retainUntil === "number" && Number.isFinite(value.retainUntil);
}

function abortError(signal?: AbortSignal): Error {
  const reason: unknown = signal?.reason;
  return reason instanceof Error ? reason : new DOMException("Operation cancelled", "AbortError");
}

function openDatabase(signal?: AbortSignal): Promise<IDBDatabase> {
  signal?.throwIfAborted();
  return new Promise((resolve, reject) => {
    const request = indexedDB.open(databaseName, 2);
    let abandoned = false;
    const cleanup = () => {
      clearTimeout(timer);
      signal?.removeEventListener("abort", cancel);
    };
    const fail = (reason: Error = new BindingUnavailable()) => {
      abandoned = true;
      cleanup();
      reject(reason);
    };
    const cancel = () => {
      try { request.transaction?.abort(); } catch { /* The open may already have completed. */ }
      fail(abortError(signal));
    };
    const timer = setTimeout(() => { fail(); }, 5_000);
    signal?.addEventListener("abort", cancel, { once: true });
    if (signal?.aborted) { cancel(); return; }
    request.onupgradeneeded = () => {
      if (abandoned || signal?.aborted) {
        request.transaction?.abort();
        return;
      }
      if (!request.result.objectStoreNames.contains(storeName)) {
        request.result.createObjectStore(storeName);
      }
      // Pre-production prototype slot: discard it, do not migrate/rebind it.
      request.transaction?.objectStore(storeName).delete("signing-key");
    };
    request.onblocked = () => { fail(); };
    request.onerror = () => { fail(); };
    request.onsuccess = () => {
      cleanup();
      if (abandoned || signal?.aborted) {
        request.result.close();
        reject(signal?.aborted ? abortError(signal) : new BindingUnavailable());
        return;
      }
      request.result.onversionchange = () => { request.result.close(); };
      resolve(request.result);
    };
  });
}

type Completion<T> = { value: T };

async function transaction<T>(
  mode: "readonly" | "readwrite",
  signal: AbortSignal | undefined,
  work: (store: IDBObjectStore, tx: IDBTransaction) => () => Completion<T>,
): Promise<Completion<T>> {
  const db = await openDatabase(signal);
  try {
    signal?.throwIfAborted();
    return await new Promise<Completion<T>>((resolve, reject) => {
      const tx = db.transaction(storeName, mode);
      let result: () => Completion<T> = () => { throw new BindingUnavailable(); };
      const cleanup = () => {
        clearTimeout(timer);
        signal?.removeEventListener("abort", cancel);
      };
      const stop = (reason: Error) => {
        try { tx.abort(); } catch { /* A committed write is reclaimed by its creator. */ }
        cleanup();
        reject(reason);
      };
      const cancel = () => { stop(abortError(signal)); };
      const timer = setTimeout(() => { stop(new BindingUnavailable()); }, 5_000);
      signal?.addEventListener("abort", cancel, { once: true });
      tx.oncomplete = () => {
        cleanup();
        if (signal?.aborted) reject(abortError(signal));
        else resolve(result());
      };
      tx.onerror = tx.onabort = () => {
        cleanup();
        reject(signal?.aborted ? abortError(signal) : new BindingUnavailable());
      };
      if (signal?.aborted) { cancel(); return; }
      try { result = work(tx.objectStore(storeName), tx); }
      catch (error) { stop(error instanceof Error ? error : new BindingUnavailable()); }
    });
  } finally {
    db.close();
  }
}

async function readBinding(keyId: string, signal?: AbortSignal): Promise<unknown> {
  const completion = await transaction("readonly", signal, (store) => {
    const request = store.get(keyId);
    let value: unknown;
    request.onsuccess = () => { value = request.result as unknown; };
    return () => ({ value });
  });
  return completion.value;
}

async function insertBinding(candidate: StoredBinding, signal: AbortSignal | undefined, onAdded: () => void): Promise<void> {
  await transaction("readwrite", signal, (store, tx) => {
    const cursor = store.openCursor();
    const now = Date.now();
    let retained = 0;
    cursor.onsuccess = () => {
      if (signal?.aborted) return;
      const row = cursor.result;
      if (row) {
        const value: unknown = row.value;
        if (isStoredBinding(value) && value.retainUntil <= now) {
          row.delete();
        } else {
          retained += 1;
        }
        row.continue();
      } else if (retained >= maximumKeys) {
        tx.abort();
      } else {
        // IndexedDB serializes this whole count/cleanup/add across tabs.
        const request = store.add(candidate, candidate.keyId);
        // A failed add never owns an existing row under the same public ID.
        request.onsuccess = onAdded;
      }
    };
    return () => ({ value: undefined });
  });
}

/** Remove a definitely unsent signer or a signer whose session IAM has ended. */
export async function forgetBrowserBinding(keyId: string): Promise<void> {
  if (!publicIdentifier.test(keyId)) throw new BindingUnavailable();
  await transaction("readwrite", AbortSignal.timeout(1_000), (store) => {
    store.delete(keyId);
    return () => ({ value: undefined });
  });
}

async function restore(value: unknown, signal?: AbortSignal): Promise<BrowserBinding> {
  signal?.throwIfAborted();
  if (!isStoredBinding(value) || value.retainUntil <= Date.now()) throw new BindingUnavailable();
  const { privateKey, publicJwk, keyId } = value;
  const algorithm = privateKey.algorithm;
  if (privateKey.type !== "private" || privateKey.extractable
    || algorithm.name !== "ECDSA" || !("namedCurve" in algorithm) || algorithm.namedCurve !== "P-256"
    || privateKey.usages.length !== 1 || privateKey.usages[0] !== "sign") {
    throw new BindingUnavailable();
  }
  const publicKey = await crypto.subtle.importKey(
    "jwk", publicJwk, { name: "ECDSA", namedCurve: "P-256" }, true, ["verify"],
  );
  signal?.throwIfAborted();
  if (await calculateThumbprint(publicKey) !== keyId) throw new BindingUnavailable();
  signal?.throwIfAborted();
  const probe = crypto.getRandomValues(new Uint8Array(32));
  const signature = await crypto.subtle.sign({ name: "ECDSA", hash: "SHA-256" }, privateKey, probe);
  signal?.throwIfAborted();
  if (!await crypto.subtle.verify({ name: "ECDSA", hash: "SHA-256" }, publicKey, signature, probe)) {
    throw new BindingUnavailable();
  }
  signal?.throwIfAborted();
  let exportRefused = false;
  try {
    await crypto.subtle.exportKey("jwk", privateKey);
  } catch {
    exportRefused = true;
  }
  signal?.throwIfAborted();
  if (!exportRefused) throw new BindingUnavailable();
  return { pair: { privateKey, publicKey }, publicJwk, keyId };
}

/**
 * A fresh attempt always gets a fresh signer. Only public identity and local
 * retention metadata accompany the non-extractable key; no server references.
 */
export async function newBrowserBinding(signal?: AbortSignal): Promise<BrowserBinding> {
  const persistence: { keyId?: string } = {};
  try {
    signal?.throwIfAborted();
    if (!isSecureContext || typeof indexedDB === "undefined") {
      throw new BindingUnavailable();
    }
    const pair = await generateKeyPair("ES256", { extractable: false });
    signal?.throwIfAborted();
    const publicJwk = await crypto.subtle.exportKey("jwk", pair.publicKey);
    signal?.throwIfAborted();
    const keyId = await calculateThumbprint(pair.publicKey);
    signal?.throwIfAborted();
    const candidate: StoredBinding = {
      privateKey: pair.privateKey,
      publicJwk,
      keyId,
      retainUntil: Date.now() + retentionMs,
    };
    await insertBinding(candidate, signal, () => { persistence.keyId = candidate.keyId; });
    signal?.throwIfAborted();
    // Exercise structured-clone persistence, not the original in-memory key.
    return await restore(await readBinding(candidate.keyId, signal), signal);
  } catch {
    if (persistence.keyId) {
      // No challenge can have been dispatched by this helper. Cleanup has its
      // own bounded deadline; storage failure leaves only the bounded TTL row.
      try { await forgetBrowserBinding(persistence.keyId); } catch { /* Fail closed. */ }
    }
    signal?.throwIfAborted();
    throw new BindingUnavailable();
  }
}

/** Restore only the exact authoritative public key ID, never a "latest" key. */
export async function browserBinding(keyId: string, signal?: AbortSignal): Promise<BrowserBinding> {
  try {
    signal?.throwIfAborted();
    if (!isSecureContext || typeof indexedDB === "undefined" || !publicIdentifier.test(keyId)) {
      throw new BindingUnavailable();
    }
    const stored = await readBinding(keyId, signal);
    const binding = await restore(stored, signal);
    if (binding.keyId !== keyId) throw new BindingUnavailable();
    return binding;
  } catch {
    signal?.throwIfAborted();
    throw new BindingUnavailable();
  }
}
