/**
 * Out-of-band Manifest V3 pre-execution Web bundle integrity verifier
 * (STORY-041.01 E2 / ADR 0511 Pillar 8.2 — WEBCAT / CodeVerify model).
 *
 * Verifies every fetched HTML/JS asset SHA-256 digest against a pinned offline
 * hardware root public key and Sigstore Rekor Merkle inclusion proof in < 5 ms
 * via browser WebCrypto before JavaScript executes.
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
  const binary = atob(b64);
  const bytes = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i += 1) {
    bytes[i] = binary.charCodeAt(i);
  }
  return bytes;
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

export function canonicalManifestBytes(manifest) {
  const sortedPaths = Object.keys(manifest.resources).sort();
  const resources = {};
  for (const path of sortedPaths) {
    resources[path] = manifest.resources[path];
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

export async function verifyRekorProofWebCrypto(leafBytes, proof) {
  if (!proof || !Number.isInteger(proof.logIndex) || !Number.isInteger(proof.treeSize)
    || proof.logIndex < 0 || proof.treeSize <= proof.logIndex || !Array.isArray(proof.hashes)) {
    return { ok: false, reason: "malformed_rekor_proof" };
  }
  let fn = proof.logIndex;
  let sn = proof.treeSize - 1;
  let current = await merkleHash(0x00, leafBytes);

  for (const siblingHex of proof.hashes) {
    const sibling = fromHex(siblingHex);
    if (!sibling) return { ok: false, reason: "invalid_rekor_hash" };
    if ((fn & 1) === 1 || fn === sn) {
      current = await merkleHash(0x01, sibling, current);
      while ((fn & 1) === 0 && fn !== 0) {
        fn >>= 1;
        sn >>= 1;
      }
    } else {
      current = await merkleHash(0x01, current, sibling);
    }
    fn >>= 1;
    sn >>= 1;
  }
  if (sn !== 0 || toHex(current) !== proof.rootHashHex) {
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
  minSequence = 1,
  assetPath,
  assetBytes,
}) {
  const started = performance.now();
  if (!envelope || envelope.schema_version !== 1) {
    return { status: "tampered", reason: "unsupported_manifest_schema" };
  }
  if (!Number.isInteger(envelope.release_sequence) || envelope.release_sequence < minSequence) {
    return { status: "tampered", reason: "sequence_rollback_detected" };
  }
  const canonical = canonicalManifestBytes(envelope);
  const sigBytes = fromBase64(envelope.signature_base64 ?? "");
  const sigValid = await globalThis.crypto.subtle.verify(
    { name: "Ed25519" },
    pinnedPublicKey,
    sigBytes,
    canonical,
  );
  if (!sigValid) {
    return { status: "tampered", reason: "invalid_offline_root_signature" };
  }
  const rekor = await verifyRekorProofWebCrypto(canonical, envelope.rekor);
  if (!rekor.ok) {
    return { status: "tampered", reason: rekor.reason };
  }
  const expectedDigest = envelope.resources?.[assetPath];
  if (typeof expectedDigest !== "string") {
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
