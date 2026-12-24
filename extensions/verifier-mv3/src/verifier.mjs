/**
 * Out-of-band Manifest V3 pre-execution Web bundle integrity verifier
 * (STORY-041.01 E2 / ADR 0511 Pillar 8.2 — WEBCAT / CodeVerify model).
 *
 * Verifies every fetched HTML/JS asset SHA-256 digest against a pinned offline
 * hardware root public key and a cryptographically signed Sigstore Rekor
 * checkpoint + RFC 6962 Merkle inclusion proof via browser WebCrypto before
 * JavaScript executes.
 */

const encoder = new TextEncoder();

function toHex(buffer) {
  return Array.from(new Uint8Array(buffer), (b) => b.toString(16).padStart(2, "0")).join("");
}

function fromHex(hex) {
  if (typeof hex !== "string" || !/^[0-9a-f]{64}$/.test(hex)) return null;
  const out = new Uint8Array(32);
  for (let i = 0; i < 32; i += 1) {
    out[i] = Number.parseInt(hex.slice(i * 2, i * 2 + 2), 16);
  }
  return out;
}

function fromBase64(b64) {
  if (typeof b64 !== "string" || b64.length === 0) return null;
  try {
    const binary = atob(b64);
    const bytes = new Uint8Array(binary.length);
    for (let i = 0; i < binary.length; i += 1) {
      bytes[i] = binary.charCodeAt(i);
    }
    return bytes;
  } catch {
    return null;
  }
}

function compareUtf8Bytes(a, b) {
  const left = encoder.encode(a);
  const right = encoder.encode(b);
  const len = Math.min(left.length, right.length);
  for (let i = 0; i < len; i += 1) {
    if (left[i] !== right[i]) return left[i] - right[i];
  }
  return left.length - right.length;
}

async function sha256Bytes(bytes) {
  const copy = new Uint8Array(bytes.byteLength);
  copy.set(bytes);
  return new Uint8Array(await globalThis.crypto.subtle.digest("SHA-256", copy));
}

async function merkleHash(prefixByte, ...chunks) {
  const total = 1 + chunks.reduce((acc, c) => acc + c.byteLength, 0);
  const buf = new Uint8Array(total);
  buf[0] = prefixByte;
  let offset = 1;
  for (const chunk of chunks) {
    buf.set(chunk, offset);
    offset += chunk.byteLength;
  }
  return sha256Bytes(buf);
}

/**
 * Canonical checkpoint bytes signed by the Rekor transparency log key.
 * Binds treeSize and rootHashHex so an attacker cannot forge a self-supplied root.
 */
export function canonicalRekorCheckpointBytes(treeSize, rootHashHex) {
  return encoder.encode(`oodhive-rekor-checkpoint/v1\n${String(treeSize)}\n${rootHashHex}\n`);
}

const FORBIDDEN_RESOURCE_KEYS = new Set(["__proto__", "constructor", "prototype"]);

export function canonicalManifestBytes(manifest) {
  if (
    !manifest ||
    typeof manifest.resources !== "object" ||
    manifest.resources === null ||
    Array.isArray(manifest.resources)
  ) {
    throw new TypeError("manifest.resources must be an object");
  }
  const sortedPaths = Object.keys(manifest.resources).sort(compareUtf8Bytes);
  const resources = Object.create(null);
  for (const path of sortedPaths) {
    if (FORBIDDEN_RESOURCE_KEYS.has(path)) {
      throw new Error("forbidden_resource_key");
    }
    Object.defineProperty(resources, path, {
      value: manifest.resources[path],
      enumerable: true,
      configurable: true,
      writable: true,
    });
  }
  return encoder.encode(
    `${JSON.stringify({
      schema_version: manifest.schema_version,
      release_sequence: manifest.release_sequence,
      version: manifest.version,
      resources,
    })}\n`,
  );
}

export async function verifyRekorProofWebCrypto(leafBytes, proof, pinnedRekorPublicKey) {
  if (
    !proof ||
    !pinnedRekorPublicKey ||
    !Number.isSafeInteger(proof.logIndex) ||
    !Number.isSafeInteger(proof.treeSize) ||
    proof.logIndex < 0 ||
    proof.treeSize <= proof.logIndex ||
    !Array.isArray(proof.hashes) ||
    typeof proof.rootHashHex !== "string" ||
    !/^[0-9a-f]{64}$/.test(proof.rootHashHex)
  ) {
    return { ok: false, reason: "malformed_rekor_proof" };
  }

  const checkpointSig = fromBase64(proof.checkpointSignatureBase64);
  if (!checkpointSig) {
    return { ok: false, reason: "invalid_rekor_checkpoint_signature" };
  }
  const checkpointPayload = canonicalRekorCheckpointBytes(proof.treeSize, proof.rootHashHex);
  let checkpointValid = false;
  try {
    checkpointValid = await globalThis.crypto.subtle.verify(
      { name: "Ed25519" },
      pinnedRekorPublicKey,
      checkpointSig,
      checkpointPayload,
    );
  } catch {
    checkpointValid = false;
  }
  if (!checkpointValid) {
    return { ok: false, reason: "invalid_rekor_checkpoint_signature" };
  }

  let fn = BigInt(proof.logIndex);
  let sn = BigInt(proof.treeSize) - 1n;
  let current = await merkleHash(0x00, leafBytes);

  for (const siblingHex of proof.hashes) {
    if (sn === 0n) return { ok: false, reason: "excess_rekor_audit_path" };
    const sibling = fromHex(siblingHex);
    if (!sibling) return { ok: false, reason: "invalid_rekor_hash" };
    if ((fn & 1n) === 1n || fn === sn) {
      current = await merkleHash(0x01, sibling, current);
      while ((fn & 1n) === 0n && fn !== 0n) {
        fn >>= 1n;
        sn >>= 1n;
      }
    } else {
      current = await merkleHash(0x01, current, sibling);
    }
    fn >>= 1n;
    sn >>= 1n;
  }
  if (sn !== 0n || toHex(current) !== proof.rootHashHex) {
    return { ok: false, reason: "rekor_root_mismatch" };
  }
  return { ok: true };
}

/**
 * Verify an observed page/script bundle before execution.
 * Returns `{ status: "verified", elapsedMs, releaseSequence }` or
 * `{ status: "tampered", reason, evidence }`.
 */
export async function verifyPreExecutionBundle({
  envelope,
  pinnedPublicKey,
  pinnedRekorPublicKey,
  minSequence = 1,
  assetPath,
  assetBytes,
}) {
  const started = performance.now();
  if (
    !envelope ||
    envelope.schema_version !== 1 ||
    typeof envelope.resources !== "object" ||
    envelope.resources === null ||
    Array.isArray(envelope.resources)
  ) {
    return { status: "tampered", reason: "unsupported_manifest_schema" };
  }
  if (!Number.isSafeInteger(envelope.release_sequence) || envelope.release_sequence < minSequence) {
    return { status: "tampered", reason: "sequence_rollback_detected" };
  }
  let canonical;
  try {
    canonical = canonicalManifestBytes(envelope);
  } catch (err) {
    return {
      status: "tampered",
      reason: err instanceof Error && err.message === "forbidden_resource_key"
        ? "forbidden_resource_key"
        : "unsupported_manifest_schema",
    };
  }
  const sigBytes = fromBase64(envelope.signature_base64);
  if (!sigBytes) {
    return { status: "tampered", reason: "invalid_offline_root_signature" };
  }
  let sigValid = false;
  try {
    sigValid = await globalThis.crypto.subtle.verify(
      { name: "Ed25519" },
      pinnedPublicKey,
      sigBytes,
      canonical,
    );
  } catch {
    sigValid = false;
  }
  if (!sigValid) {
    return { status: "tampered", reason: "invalid_offline_root_signature" };
  }
  const rekor = await verifyRekorProofWebCrypto(canonical, envelope.rekor, pinnedRekorPublicKey);
  if (!rekor.ok) {
    return { status: "tampered", reason: rekor.reason };
  }
  if (typeof assetPath !== "string" || !Object.hasOwn(envelope.resources, assetPath)) {
    return { status: "tampered", reason: "undeclared_asset" };
  }
  const expectedDigest = envelope.resources[assetPath];
  if (typeof expectedDigest !== "string" || !/^[0-9a-f]{64}$/.test(expectedDigest)) {
    return { status: "tampered", reason: "undeclared_asset" };
  }
  const actualDigest = toHex(await sha256Bytes(assetBytes));
  if (actualDigest !== expectedDigest) {
    return {
      status: "tampered",
      reason: "asset_digest_mismatch",
      evidence: {
        assetPath,
        expectedDigest,
        actualDigest,
        releaseSequence: envelope.release_sequence,
      },
    };
  }
  return {
    status: "verified",
    releaseSequence: envelope.release_sequence,
    elapsedMs: performance.now() - started,
  };
}
