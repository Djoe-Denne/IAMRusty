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
  signRekorCheckpoint,
  verifyRekorInclusionProof,
  verifySignedManifest,
} from "./manifest-sign.mjs";

function makeTwoLeafRekorProof(targetLeafBytes, rekorPrivPem) {
  const leaf0 = merkleLeafHash(targetLeafBytes);
  const leaf1 = merkleLeafHash(Buffer.from("other-rekor-entry", "utf8"));
  const root = merkleNodeHash(leaf0, leaf1);
  const rootHashHex = root.toString("hex");
  return {
    logIndex: 0,
    treeSize: 2,
    hashes: [leaf1.toString("hex")],
    rootHashHex,
    checkpointSignatureBase64: signRekorCheckpoint(2, rootHashHex, rekorPrivPem),
  };
}

test("STORY-041.01 offline manifest signing, signed Rekor Merkle inclusion, tamper, undeclared asset & rollback detection", () => {
  const { publicKey, privateKey } = generateKeyPairSync("ed25519");
  const { publicKey: roguePublicKey, privateKey: roguePrivateKey } = generateKeyPairSync("ed25519");
  const { publicKey: rekorPublicKey, privateKey: rekorPrivateKey } = generateKeyPairSync("ed25519");
  const pubPem = publicKey.export({ type: "spki", format: "pem" }).toString();
  const privPem = privateKey.export({ type: "pkcs8", format: "pem" }).toString();
  const roguePem = roguePublicKey.export({ type: "spki", format: "pem" }).toString();
  const roguePrivPem = roguePrivateKey.export({ type: "pkcs8", format: "pem" }).toString();
  const rekorPubPem = rekorPublicKey.export({ type: "spki", format: "pem" }).toString();
  const rekorPrivPem = rekorPrivateKey.export({ type: "pkcs8", format: "pem" }).toString();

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
  const rekorProof = makeTwoLeafRekorProof(canonicalManifestPayload(unsigned), rekorPrivPem);
  const signed = createSignedManifest({
    version: unsigned.version,
    releaseSequence: unsigned.release_sequence,
    resources,
    privateKeyPem: privPem,
    keyId: "yubikey-5-fips-primary",
    rekorProof,
  });

  // 1. Valid manifest + signed Rekor checkpoint + exact bytes PASS.
  assert.deepEqual(
    verifySignedManifest(signed, {
      pinnedPublicKeyPem: pubPem,
      pinnedRekorPublicKeyPem: rekorPubPem,
      minSequence: 42,
      observedAssets: assets,
    }),
    { ok: true, releaseSequence: 42 },
  );

  // 2. 1-byte tampered JS bundle MUST fail.
  const tamperedAssets = {
    ...assets,
    "assets/app.js": Buffer.from("console.log('oodhive TAMPERED');", "utf8"),
  };
  assert.equal(
    verifySignedManifest(signed, {
      pinnedPublicKeyPem: pubPem,
      pinnedRekorPublicKeyPem: rekorPubPem,
      minSequence: 42,
      observedAssets: tamperedAssets,
    }).ok,
    false,
  );

  // 3. Extra undeclared asset in observed dist MUST fail.
  const extraAssets = {
    ...assets,
    "assets/injected.js": Buffer.from("alert(1)", "utf8"),
  };
  assert.equal(
    verifySignedManifest(signed, {
      pinnedPublicKeyPem: pubPem,
      pinnedRekorPublicKeyPem: rekorPubPem,
      minSequence: 42,
      observedAssets: extraAssets,
    }).reason,
    "undeclared_observed_asset:assets/injected.js",
  );

  // 4. Wrong pinned root public key MUST fail.
  assert.equal(
    verifySignedManifest(signed, {
      pinnedPublicKeyPem: roguePem,
      pinnedRekorPublicKeyPem: rekorPubPem,
      minSequence: 42,
      observedAssets: assets,
    }).reason,
    "invalid_offline_signature",
  );

  // 5. Sequence rollback MUST fail.
  assert.equal(
    verifySignedManifest(signed, {
      pinnedPublicKeyPem: pubPem,
      pinnedRekorPublicKeyPem: rekorPubPem,
      minSequence: 43,
      observedAssets: assets,
    }).reason,
    "sequence_rollback_detected",
  );

  // 6. Forged Rekor checkpoint signed by rogue key MUST fail.
  const forgedRekor = {
    ...signed,
    rekor: {
      ...rekorProof,
      checkpointSignatureBase64: signRekorCheckpoint(2, rekorProof.rootHashHex, roguePrivPem),
    },
  };
  assert.equal(
    verifySignedManifest(forgedRekor, {
      pinnedPublicKeyPem: pubPem,
      pinnedRekorPublicKeyPem: rekorPubPem,
      minSequence: 42,
      observedAssets: assets,
    }).reason,
    "invalid_rekor_checkpoint_signature",
  );

  // 7. Signed checkpoint with corrupted Merkle path MUST fail.
  const wrongRoot = "0".repeat(64);
  const badRekor = {
    ...signed,
    rekor: {
      ...rekorProof,
      rootHashHex: wrongRoot,
      checkpointSignatureBase64: signRekorCheckpoint(2, wrongRoot, rekorPrivPem),
    },
  };
  assert.equal(
    verifySignedManifest(badRekor, {
      pinnedPublicKeyPem: pubPem,
      pinnedRekorPublicKeyPem: rekorPubPem,
      minSequence: 42,
      observedAssets: assets,
    }).reason,
    "rekor_root_hash_mismatch",
  );

  // 8. Rekor index > 2^31 verifies via BigInt without 32-bit overflow.
  const highIndex = 2_147_483_649;
  const highTreeSize = highIndex + 1;
  const leaf = Buffer.from("big-rekor-leaf", "utf8");
  let cur = merkleLeafHash(leaf);
  const sibs = [];
  for (let i = 0; i < 2; i += 1) {
    const s = Buffer.alloc(32, i + 3);
    sibs.push(s.toString("hex"));
    cur = merkleNodeHash(s, cur);
  }
  const highRoot = cur.toString("hex");
  assert.deepEqual(
    verifyRekorInclusionProof(
      leaf,
      {
        logIndex: highIndex,
        treeSize: highTreeSize,
        hashes: sibs,
        rootHashHex: highRoot,
        checkpointSignatureBase64: signRekorCheckpoint(highTreeSize, highRoot, rekorPrivPem),
      },
      { pinnedRekorPublicKeyPem: rekorPubPem },
    ),
    { ok: true },
  );

  // 9. Excess trailing Rekor audit path hashes MUST fail closed (RFC 6962).
  const singleLeafRoot = merkleLeafHash(leaf).toString("hex");
  const trailingHash = "a".repeat(64);
  assert.deepEqual(
    verifyRekorInclusionProof(
      leaf,
      {
        logIndex: 0,
        treeSize: 1,
        hashes: [trailingHash],
        rootHashHex: singleLeafRoot,
        checkpointSignatureBase64: signRekorCheckpoint(1, singleLeafRoot, rekorPrivPem),
      },
      { pinnedRekorPublicKeyPem: rekorPubPem },
    ),
    { ok: false, reason: "excess_rekor_audit_path" },
  );

  // 10. Prototype-polluting resource keys MUST fail closed.
  const pollutedResources = JSON.parse(`{"__proto__":"${"0".repeat(64)}","assets/app.js":"${resources["assets/app.js"]}"}`);
  assert.deepEqual(
    verifySignedManifest(
      { ...signed, resources: pollutedResources },
      {
        pinnedPublicKeyPem: pubPem,
        pinnedRekorPublicKeyPem: rekorPubPem,
        minSequence: 42,
      },
    ),
    { ok: false, reason: "forbidden_resource_key" },
  );
});
