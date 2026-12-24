/**
 * Offline hardware-key manifest signing envelope and Sigstore Rekor RFC 6962
 * Merkle inclusion proof verification for reproducible `web/` builds
 * (STORY-041.01 E1 / ADR 0511 Pillar 8.1).
 */
import { Buffer } from "node:buffer";
import { createHash, sign, verify } from "node:crypto";

export const MANIFEST_SCHEMA_VERSION = 1;

/** Compute canonical SHA-256 hex digest of UTF-8 text or raw bytes. */
export function sha256Hex(data) {
  return createHash("sha256").update(data).digest("hex");
}

/** RFC 6962 leaf hash: `SHA-256(0x00 || data)`. */
export function merkleLeafHash(leafBytes) {
  return createHash("sha256")
    .update(Buffer.from([0x00]))
    .update(leafBytes)
    .digest();
}

/** RFC 6962 interior node hash: `SHA-256(0x01 || left || right)`. */
export function merkleNodeHash(left, right) {
  return createHash("sha256")
    .update(Buffer.from([0x01]))
    .update(left)
    .update(right)
    .digest();
}

/** Canonical checkpoint payload signed by the Rekor transparency log key. */
export function canonicalRekorCheckpointPayload(treeSize, rootHashHex) {
  return Buffer.from(`oodhive-rekor-checkpoint/v1\n${String(treeSize)}\n${rootHashHex}\n`, "utf8");
}

/** Sign a Rekor checkpoint root for inclusion proofs. */
export function signRekorCheckpoint(treeSize, rootHashHex, rekorPrivateKeyPem) {
  return sign(null, canonicalRekorCheckpointPayload(treeSize, rootHashHex), rekorPrivateKeyPem).toString("base64");
}

const FORBIDDEN_RESOURCE_KEYS = new Set(["__proto__", "constructor", "prototype"]);

/**
 * Canonical bytes signed offline by the hardware release key (YubiKey 5 FIPS).
 * Covers schema version, monotonic release sequence, version tag, and exact
 * sorted `path -> sha256` resource map.
 */
export function canonicalManifestPayload(manifest) {
  if (
    !manifest ||
    typeof manifest.resources !== "object" ||
    manifest.resources === null ||
    Array.isArray(manifest.resources)
  ) {
    throw new TypeError("manifest.resources must be an object");
  }
  const sortedPaths = Object.keys(manifest.resources).sort((a, b) =>
    Buffer.compare(Buffer.from(a, "utf8"), Buffer.from(b, "utf8")),
  );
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
  return Buffer.from(
    `${JSON.stringify({
      schema_version: manifest.schema_version,
      release_sequence: manifest.release_sequence,
      version: manifest.version,
      resources,
    })}\n`,
    "utf8",
  );
}

/**
 * Create a signed manifest envelope using an offline Ed25519 or ECDSA P-256 private key.
 * In production releases this runs offline on a hardware-backed key (YubiKey 5 FIPS).
 */
export function createSignedManifest({
  version,
  releaseSequence,
  resources,
  privateKeyPem,
  keyId,
  rekorProof,
}) {
  if (!Number.isSafeInteger(releaseSequence) || releaseSequence < 1) {
    throw new Error("releaseSequence must be a positive integer");
  }
  const manifest = {
    schema_version: MANIFEST_SCHEMA_VERSION,
    release_sequence: releaseSequence,
    version,
    resources,
  };
  const payload = canonicalManifestPayload(manifest);
  const signature = sign(null, payload, privateKeyPem).toString("base64");
  return {
    ...manifest,
    key_id: keyId,
    signature_base64: signature,
    rekor: rekorProof,
  };
}

/**
 * Verify an RFC 6962 Merkle inclusion proof against a cryptographically signed
 * Rekor checkpoint root hash using BigInt arithmetic (safe beyond 2^31 entries).
 */
export function verifyRekorInclusionProof(leafBytes, proof, { pinnedRekorPublicKeyPem } = {}) {
  if (
    !proof ||
    !pinnedRekorPublicKeyPem ||
    !Number.isSafeInteger(proof.logIndex) ||
    !Number.isSafeInteger(proof.treeSize) ||
    proof.logIndex < 0 ||
    proof.treeSize <= proof.logIndex ||
    !Array.isArray(proof.hashes) ||
    typeof proof.rootHashHex !== "string" ||
    !/^[0-9a-f]{64}$/.test(proof.rootHashHex) ||
    typeof proof.checkpointSignatureBase64 !== "string" ||
    proof.checkpointSignatureBase64.length === 0
  ) {
    return { ok: false, reason: "malformed_rekor_proof" };
  }

  try {
    const checkpointSig = Buffer.from(proof.checkpointSignatureBase64, "base64");
    const checkpointValid = verify(
      null,
      canonicalRekorCheckpointPayload(proof.treeSize, proof.rootHashHex),
      pinnedRekorPublicKeyPem,
      checkpointSig,
    );
    if (!checkpointValid) {
      return { ok: false, reason: "invalid_rekor_checkpoint_signature" };
    }
  } catch {
    return { ok: false, reason: "invalid_rekor_checkpoint_signature" };
  }

  let fn = BigInt(proof.logIndex);
  let sn = BigInt(proof.treeSize) - 1n;
  let current = merkleLeafHash(leafBytes);

  for (const siblingHex of proof.hashes) {
    if (sn === 0n) {
      return { ok: false, reason: "excess_rekor_audit_path" };
    }
    if (typeof siblingHex !== "string" || !/^[0-9a-f]{64}$/.test(siblingHex)) {
      return { ok: false, reason: "invalid_rekor_hash_hex" };
    }
    const sibling = Buffer.from(siblingHex, "hex");
    if ((fn & 1n) === 1n || fn === sn) {
      current = merkleNodeHash(sibling, current);
      while ((fn & 1n) === 0n && fn !== 0n) {
        fn >>= 1n;
        sn >>= 1n;
      }
    } else {
      current = merkleNodeHash(current, sibling);
    }
    fn >>= 1n;
    sn >>= 1n;
  }

  if (sn !== 0n) {
    return { ok: false, reason: "incomplete_rekor_audit_path" };
  }
  if (current.toString("hex") !== proof.rootHashHex) {
    return { ok: false, reason: "rekor_root_hash_mismatch" };
  }
  return { ok: true };
}

/**
 * Full verification of a signed `web-integrity-manifest.json` against a pinned
 * offline root public key, monotonic anti-rollback floor, signed Rekor inclusion proof,
 * and exact `path -> Buffer` observed asset map (rejects missing, tampered, or extra assets).
 */
export function verifySignedManifest(
  envelope,
  { pinnedPublicKeyPem, pinnedRekorPublicKeyPem, minSequence = 1, observedAssets },
) {
  if (
    !envelope ||
    envelope.schema_version !== MANIFEST_SCHEMA_VERSION ||
    typeof envelope.resources !== "object" ||
    envelope.resources === null ||
    Array.isArray(envelope.resources)
  ) {
    return { ok: false, reason: "unsupported_schema_version" };
  }
  if (!Number.isSafeInteger(envelope.release_sequence) || envelope.release_sequence < minSequence) {
    return { ok: false, reason: "sequence_rollback_detected" };
  }
  let payload;
  try {
    payload = canonicalManifestPayload(envelope);
  } catch (err) {
    return { ok: false, reason: err instanceof Error && err.message === "forbidden_resource_key" ? "forbidden_resource_key" : "unsupported_schema_version" };
  }
  const sigBytes = Buffer.from(envelope.signature_base64 ?? "", "base64");
  let sigValid;
  try {
    sigValid = verify(null, payload, pinnedPublicKeyPem, sigBytes);
  } catch {
    sigValid = false;
  }
  if (!sigValid) {
    return { ok: false, reason: "invalid_offline_signature" };
  }
  const rekorCheck = verifyRekorInclusionProof(payload, envelope.rekor, { pinnedRekorPublicKeyPem });
  if (!rekorCheck.ok) {
    return rekorCheck;
  }
  if (observedAssets) {
    for (const observedPath of Object.keys(observedAssets)) {
      if (!Object.hasOwn(envelope.resources, observedPath)) {
        return { ok: false, reason: `undeclared_observed_asset:${observedPath}` };
      }
    }
    for (const [assetPath, expectedHash] of Object.entries(envelope.resources)) {
      if (!Object.hasOwn(observedAssets, assetPath)) {
        return { ok: false, reason: `missing_asset:${assetPath}` };
      }
      const observed = observedAssets[assetPath];
      if (!observed) {
        return { ok: false, reason: `missing_asset:${assetPath}` };
      }
      if (sha256Hex(observed) !== expectedHash) {
        return { ok: false, reason: `tampered_asset:${assetPath}` };
      }
    }
  }
  return { ok: true, releaseSequence: envelope.release_sequence };
}
