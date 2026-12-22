import assert from "node:assert/strict";
import { Buffer } from "node:buffer";
import { generateKeyPairSync } from "node:crypto";
import test from "node:test";
import {
  canonicalManifestPayload,
  createSignedManifest,
  merkleLeafHash,
  merkleNodeHash,
  sha256Hex,
  verifySignedManifest,
} from "./manifest-sign.mjs";

function makeTwoLeafRekorProof(targetLeafBytes) {
  const leaf0 = merkleLeafHash(targetLeafBytes);
  const leaf1 = merkleLeafHash(Buffer.from("other-rekor-entry", "utf8"));
  const root = merkleNodeHash(leaf0, leaf1);
  return {
    logIndex: 0,
    treeSize: 2,
    hashes: [leaf1.toString("hex")],
    rootHashHex: root.toString("hex"),
  };
}

test("STORY-041.01 offline manifest signing, Rekor Merkle inclusion, tamper & rollback detection", () => {
  const { publicKey, privateKey } = generateKeyPairSync("ed25519");
  const { publicKey: roguePublicKey } = generateKeyPairSync("ed25519");
  const pubPem = publicKey.export({ type: "spki", format: "pem" }).toString();
  const privPem = privateKey.export({ type: "pkcs8", format: "pem" }).toString();
  const roguePem = roguePublicKey.export({ type: "spki", format: "pem" }).toString();

  const assets = {
    "index.html": Buffer.from("<!doctype html><script src='/assets/app.js'></script>", "utf8"),
    "assets/app.js": Buffer.from("console.log('oodhive verified');", "utf8"),
  };
  const resources = Object.fromEntries(
    Object.entries(assets).map(([k, v]) => [k, sha256Hex(v)]),
  );

  const unsigned = {
    schema_version: 1,
    release_sequence: 42,
    version: "2026.12.22",
    resources,
  };
  const rekorProof = makeTwoLeafRekorProof(canonicalManifestPayload(unsigned));
  const signed = createSignedManifest({
    version: unsigned.version,
    releaseSequence: unsigned.release_sequence,
    resources,
    privateKeyPem: privPem,
    keyId: "yubikey-5-fips-primary",
    rekorProof,
  });

  // 1. Valid manifest + Rekor proof + exact bytes PASS.
  assert.deepEqual(
    verifySignedManifest(signed, { pinnedPublicKeyPem: pubPem, minSequence: 42, observedAssets: assets }),
    { ok: true, releaseSequence: 42 },
  );

  // 2. 1-byte tampered JS bundle MUST fail.
  const tamperedAssets = {
    ...assets,
    "assets/app.js": Buffer.from("console.log('oodhive TAMPERED');", "utf8"),
  };
  assert.equal(
    verifySignedManifest(signed, { pinnedPublicKeyPem: pubPem, minSequence: 42, observedAssets: tamperedAssets }).ok,
    false,
  );

  // 3. Wrong pinned root public key MUST fail.
  assert.equal(
    verifySignedManifest(signed, { pinnedPublicKeyPem: roguePem, minSequence: 42, observedAssets: assets }).reason,
    "invalid_offline_signature",
  );

  // 4. Sequence rollback MUST fail.
  assert.equal(
    verifySignedManifest(signed, { pinnedPublicKeyPem: pubPem, minSequence: 43, observedAssets: assets }).reason,
    "sequence_rollback_detected",
  );

  // 5. Corrupted Rekor audit path MUST fail.
  const badRekor = { ...signed, rekor: { ...rekorProof, rootHashHex: "0".repeat(64) } };
  assert.equal(
    verifySignedManifest(badRekor, { pinnedPublicKeyPem: pubPem, minSequence: 42, observedAssets: assets }).reason,
    "rekor_root_hash_mismatch",
  );
});
