import assert from "node:assert/strict";
import test from "node:test";
import {
  applyBadgeState,
  buildBlockedPageUrl,
  handleVerifiedAssetLoad,
  registerVerifierListeners,
} from "../src/background.mjs";
import {
  canonicalManifestBytes,
  canonicalRekorCheckpointBytes,
  verifyPreExecutionBundle,
  verifyRekorProofWebCrypto,
} from "../src/verifier.mjs";

async function sha256Hex(bytes) {
  const buf = await globalThis.crypto.subtle.digest("SHA-256", bytes);
  return Array.from(new Uint8Array(buf), (b) => b.toString(16).padStart(2, "0")).join("");
}

async function merkleLeaf(bytes) {
  const out = new Uint8Array(1 + bytes.byteLength);
  out[0] = 0x00;
  out.set(bytes, 1);
  return new Uint8Array(await globalThis.crypto.subtle.digest("SHA-256", out));
}

async function merkleNode(left, right) {
  const out = new Uint8Array(1 + left.byteLength + right.byteLength);
  out[0] = 0x01;
  out.set(left, 1);
  out.set(right, 1 + left.byteLength);
  return new Uint8Array(await globalThis.crypto.subtle.digest("SHA-256", out));
}

async function signCheckpoint(rekorPrivateKey, treeSize, rootHashHex) {
  const sig = await globalThis.crypto.subtle.sign(
    { name: "Ed25519" },
    rekorPrivateKey,
    canonicalRekorCheckpointBytes(treeSize, rootHashHex),
  );
  return Buffer.from(sig).toString("base64");
}

test("STORY-041.01 MV3 extension verifies authentic bundle with signed Rekor checkpoint and aborts on tamper/forgery", async () => {
  const keyPair = await globalThis.crypto.subtle.generateKey({ name: "Ed25519" }, true, ["sign", "verify"]);
  const roguePair = await globalThis.crypto.subtle.generateKey({ name: "Ed25519" }, true, ["sign", "verify"]);
  const rekorPair = await globalThis.crypto.subtle.generateKey({ name: "Ed25519" }, true, ["sign", "verify"]);

  const jsBytes = new TextEncoder().encode("export const app = 'oodhive';");
  const tamperedBytes = new TextEncoder().encode("export const app = 'pwned!!';");
  const manifest = {
    schema_version: 1,
    release_sequence: 10,
    version: "2026.12.22",
    resources: {
      "assets/app.js": await sha256Hex(jsBytes),
    },
  };
  const canonical = canonicalManifestBytes(manifest);
  const sigBuf = await globalThis.crypto.subtle.sign({ name: "Ed25519" }, keyPair.privateKey, canonical);
  const sigB64 = Buffer.from(sigBuf).toString("base64");
  const leafHash = await merkleLeaf(canonical);
  const rootHashHex = Buffer.from(leafHash).toString("hex");
  const envelope = {
    ...manifest,
    signature_base64: sigB64,
    rekor: {
      logIndex: 0,
      treeSize: 1,
      hashes: [],
      rootHashHex,
      checkpointSignatureBase64: await signCheckpoint(rekorPair.privateKey, 1, rootHashHex),
    },
  };

  // Authentic bundle verification.
  const ok = await verifyPreExecutionBundle({
    envelope,
    pinnedPublicKey: keyPair.publicKey,
    pinnedRekorPublicKey: rekorPair.publicKey,
    minSequence: 10,
    assetPath: "assets/app.js",
    assetBytes: jsBytes,
  });
  assert.equal(ok.status, "verified");
  assert.equal(ok.releaseSequence, 10);

  // Forged offline Rekor checkpoint (signed by rogue key or missing) MUST fail.
  const forgedRekorEnvelope = {
    ...envelope,
    rekor: {
      ...envelope.rekor,
      checkpointSignatureBase64: await signCheckpoint(roguePair.privateKey, 1, rootHashHex),
    },
  };
  const forgedRekor = await verifyPreExecutionBundle({
    envelope: forgedRekorEnvelope,
    pinnedPublicKey: keyPair.publicKey,
    pinnedRekorPublicKey: rekorPair.publicKey,
    minSequence: 10,
    assetPath: "assets/app.js",
    assetBytes: jsBytes,
  });
  assert.equal(forgedRekor.status, "tampered");
  assert.equal(forgedRekor.reason, "invalid_rekor_checkpoint_signature");

  // 1-byte tampered script aborts with forensic evidence.
  const tampered = await verifyPreExecutionBundle({
    envelope,
    pinnedPublicKey: keyPair.publicKey,
    pinnedRekorPublicKey: rekorPair.publicKey,
    minSequence: 10,
    assetPath: "assets/app.js",
    assetBytes: tamperedBytes,
  });
  assert.equal(tampered.status, "tampered");
  assert.equal(tampered.reason, "asset_digest_mismatch");
  assert.equal(tampered.evidence.assetPath, "assets/app.js");

  // Prototype property lookup and malformed base64 fail closed without throwing.
  const protoLookup = await verifyPreExecutionBundle({
    envelope,
    pinnedPublicKey: keyPair.publicKey,
    pinnedRekorPublicKey: rekorPair.publicKey,
    minSequence: 10,
    assetPath: "toString",
    assetBytes: jsBytes,
  });
  assert.equal(protoLookup.status, "tampered");
  assert.equal(protoLookup.reason, "undeclared_asset");

  const badBase64 = await verifyPreExecutionBundle({
    envelope: { ...envelope, signature_base64: "%%%not-base64%%%" },
    pinnedPublicKey: keyPair.publicKey,
    pinnedRekorPublicKey: rekorPair.publicKey,
    minSequence: 10,
    assetPath: "assets/app.js",
    assetBytes: jsBytes,
  });
  assert.equal(badBase64.status, "tampered");
  assert.equal(badBase64.reason, "invalid_offline_root_signature");

  // Wrong root public key and sequence rollback are rejected.
  const badKey = await verifyPreExecutionBundle({
    envelope,
    pinnedPublicKey: roguePair.publicKey,
    pinnedRekorPublicKey: rekorPair.publicKey,
    minSequence: 10,
    assetPath: "assets/app.js",
    assetBytes: jsBytes,
  });
  assert.equal(badKey.status, "tampered");
  assert.equal(badKey.reason, "invalid_offline_root_signature");

  const rollback = await verifyPreExecutionBundle({
    envelope,
    pinnedPublicKey: keyPair.publicKey,
    pinnedRekorPublicKey: rekorPair.publicKey,
    minSequence: 11,
    assetPath: "assets/app.js",
    assetBytes: jsBytes,
  });
  assert.equal(rollback.status, "tampered");
  assert.equal(rollback.reason, "sequence_rollback_detected");

  // Badge, blocked URL, and MV3 listener registration + redirect.
  const calls = [];
  const redirected = [];
  const chromeApi = {
    action: {
      setBadgeText: (v) => calls.push(["text", v.text]),
      setBadgeBackgroundColor: (v) => calls.push(["color", v.color]),
    },
    runtime: { getURL: (p) => `chrome-extension://oodhive/${p}` },
    tabs: { update: async (tabId, opts) => redirected.push([tabId, opts.url]) },
    webRequest: { onCompleted: { addListener: (fn) => calls.push(["listener", typeof fn]) } },
  };
  applyBadgeState(chromeApi.action, "verified");
  applyBadgeState(chromeApi.action, "tampered");
  assert.equal(
    buildBlockedPageUrl(chromeApi.runtime, "asset_digest_mismatch", "assets/app.js"),
    "chrome-extension://oodhive/blocked.html?reason=asset_digest_mismatch&asset=assets%2Fapp.js",
  );
  assert.equal(registerVerifierListeners(chromeApi, async () => null), true);
  await handleVerifiedAssetLoad({
    chromeApi,
    tabId: 7,
    envelope,
    pinnedPublicKey: keyPair.publicKey,
    pinnedRekorPublicKey: rekorPair.publicKey,
    minSequence: 10,
    assetPath: "assets/app.js",
    assetBytes: tamperedBytes,
  });
  assert.equal(redirected.length, 1);
  assert.equal(redirected[0][0], 7);
  assert.ok(redirected[0][1].includes("blocked.html?reason=asset_digest_mismatch"));
});

test("MV3 Rekor Merkle verification supports > 2^31 log indices via BigInt without overflow", async () => {
  const rekorPair = await globalThis.crypto.subtle.generateKey({ name: "Ed25519" }, true, ["sign", "verify"]);
  const leafBytes = new TextEncoder().encode("high-index-manifest");
  const logIndex = 2_147_483_649; // 2^31 + 1 (overflows 32-bit signed shifts)
  const treeSize = logIndex + 1;
  let current = await merkleLeaf(leafBytes);
  const hashes = [];
  // For index = 2^31 + 1, treeSize = 2^31 + 2: bits set at 0 and 31 -> 2 left siblings.
  for (let i = 0; i < 2; i += 1) {
    const sibling = new Uint8Array(32).fill(i + 1);
    hashes.push(Buffer.from(sibling).toString("hex"));
    current = await merkleNode(sibling, current);
  }
  const rootHashHex = Buffer.from(current).toString("hex");
  const result = await verifyRekorProofWebCrypto(
    leafBytes,
    {
      logIndex,
      treeSize,
      hashes,
      rootHashHex,
      checkpointSignatureBase64: await signCheckpoint(rekorPair.privateKey, treeSize, rootHashHex),
    },
    rekorPair.publicKey,
  );
  assert.deepEqual(result, { ok: true });

  // Excess trailing hashes on a single-entry tree MUST fail closed (RFC 6962).
  const singleRoot = Buffer.from(await merkleLeaf(leafBytes)).toString("hex");
  const excess = await verifyRekorProofWebCrypto(
    leafBytes,
    {
      logIndex: 0,
      treeSize: 1,
      hashes: ["b".repeat(64)],
      rootHashHex: singleRoot,
      checkpointSignatureBase64: await signCheckpoint(rekorPair.privateKey, 1, singleRoot),
    },
    rekorPair.publicKey,
  );
  assert.deepEqual(excess, { ok: false, reason: "excess_rekor_audit_path" });

  // Prototype-polluting keys inside manifest.resources MUST fail closed.
  const polluted = JSON.parse(`{"schema_version":1,"release_sequence":10,"version":"2026.12.24","resources":{"__proto__":"${"0".repeat(64)}"}}`);
  const protoRejected = await verifyPreExecutionBundle({
    envelope: polluted,
    pinnedPublicKey: rekorPair.publicKey,
    pinnedRekorPublicKey: rekorPair.publicKey,
    minSequence: 10,
    assetPath: "assets/app.js",
    assetBytes: leafBytes,
  });
  assert.equal(protoRejected.status, "tampered");
  assert.equal(protoRejected.reason, "forbidden_resource_key");
});
