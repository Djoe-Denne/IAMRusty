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

/**
 * Canonical bytes signed offline by the hardware release key (YubiKey 5 FIPS).
 * Covers schema version, monotonic release sequence, version tag, and exact
 * sorted `path -> sha256` resource map.
 */
export function canonicalManifestPayload(manifest) {
  const sortedPaths = Object.keys(manifest.resources).sort((a, b) =>
    Buffer.compare(Buffer.from(a, "utf8"), Buffer.from(b, "utf8")),
  );
  const resources = {};
  for (const path of sortedPaths) {
    resources[path] = manifest.resources[path];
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
  if (!Number.isInteger(releaseSequence) || releaseSequence < 1) {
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
 * Verify an RFC 6962 Merkle inclusion proof against a signed Rekor checkpoint root hash.
 */
export function verifyRekorInclusionProof(leafBytes, proof) {
  if (
    !proof ||
    !Number.isInteger(proof.logIndex) ||
    !Number.isInteger(proof.treeSize) ||
    proof.logIndex < 0 ||
    proof.treeSize <= proof.logIndex ||
    !Array.isArray(proof.hashes) ||
    typeof proof.rootHashHex !== "string"
  ) {
    return { ok: false, reason: "malformed_rekor_proof" };
  }
  let fn = proof.logIndex;
  let sn = proof.treeSize - 1;
  let current = merkleLeafHash(leafBytes);

  for (const siblingHex of proof.hashes) {
    if (typeof siblingHex !== "string" || !/^[0-9a-f]{64}$/.test(siblingHex)) {
      return { ok: false, reason: "invalid_rekor_hash_hex" };
    }
    const sibling = Buffer.from(siblingHex, "hex");
    if ((fn & 1) === 1 || fn === sn) {
      current = merkleNodeHash(sibling, current);
      while ((fn & 1) === 0 && fn !== 0) {
        fn >>= 1;
        sn >>= 1;
      }
    } else {
      current = merkleNodeHash(current, sibling);
    }
    fn >>= 1;
    sn >>= 1;
  }

  if (sn !== 0) {
    return { ok: false, reason: "incomplete_rekor_audit_path" };
  }
  if (current.toString("hex") !== proof.rootHashHex) {
    return { ok: false, reason: "rekor_root_hash_mismatch" };
  }
  return { ok: true };
}

/**
 * Full verification of a signed `web-integrity-manifest.json` against a pinned
 * offline root public key, monotonic anti-rollback floor, Rekor inclusion proof,
 * and observed `path -> Buffer` asset map.
 */
export function verifySignedManifest(envelope, { pinnedPublicKeyPem, minSequence = 1, observedAssets }) {
  if (!envelope || envelope.schema_version !== MANIFEST_SCHEMA_VERSION) {
    return { ok: false, reason: "unsupported_schema_version" };
  }
  if (!Number.isInteger(envelope.release_sequence) || envelope.release_sequence < minSequence) {
    return { ok: false, reason: "sequence_rollback_detected" };
  }
  const payload = canonicalManifestPayload(envelope);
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
  const rekorCheck = verifyRekorInclusionProof(payload, envelope.rekor);
  if (!rekorCheck.ok) {
    return rekorCheck;
  }
  if (observedAssets) {
    for (const [assetPath, expectedHash] of Object.entries(envelope.resources)) {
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
