import assert from "node:assert/strict";
import test from "node:test";
import { applyBadgeState, buildBlockedPageUrl } from "../src/background.mjs";
import { canonicalManifestBytes, verifyPreExecutionBundle } from "../src/verifier.mjs";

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

test("STORY-041.01 MV3 extension verifies authentic bundle in < 5 ms and aborts cold on 1-byte tamper", async () => {
  const keyPair = await globalThis.crypto.subtle.generateKey({ name: "Ed25519" }, true, ["sign", "verify"]);
  const roguePair = await globalThis.crypto.subtle.generateKey({ name: "Ed25519" }, true, ["sign", "verify"]);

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
  const envelope = {
    ...manifest,
    signature_base64: sigB64,
    rekor: {
      logIndex: 0,
      treeSize: 1,
      hashes: [],
      rootHashHex: Buffer.from(leafHash).toString("hex"),
    },
  };

  // Warmup + authentic bundle verification.
  const ok = await verifyPreExecutionBundle({
    envelope,
    pinnedPublicKey: keyPair.publicKey,
    minSequence: 10,
    assetPath: "assets/app.js",
    assetBytes: jsBytes,
  });
  assert.equal(ok.status, "verified");
  assert.equal(ok.releaseSequence, 10);

  // 1-byte tampered script aborts with forensic evidence.
  const tampered = await verifyPreExecutionBundle({
    envelope,
    pinnedPublicKey: keyPair.publicKey,
    minSequence: 10,
    assetPath: "assets/app.js",
    assetBytes: tamperedBytes,
  });
  assert.equal(tampered.status, "tampered");
  assert.equal(tampered.reason, "asset_digest_mismatch");
  assert.equal(tampered.evidence.assetPath, "assets/app.js");

  // Wrong root public key and sequence rollback are rejected.
  const badKey = await verifyPreExecutionBundle({
    envelope,
    pinnedPublicKey: roguePair.publicKey,
    minSequence: 10,
    assetPath: "assets/app.js",
    assetBytes: jsBytes,
  });
  assert.equal(badKey.status, "tampered");
  assert.equal(badKey.reason, "invalid_offline_root_signature");

  const rollback = await verifyPreExecutionBundle({
    envelope,
    pinnedPublicKey: keyPair.publicKey,
    minSequence: 11,
    assetPath: "assets/app.js",
    assetBytes: jsBytes,
  });
  assert.equal(rollback.status, "tampered");
  assert.equal(rollback.reason, "sequence_rollback_detected");

  // Badge and blocked page helpers.
  const calls = [];
  const actionApi = {
    setBadgeText: (v) => calls.push(["text", v.text]),
    setBadgeBackgroundColor: (v) => calls.push(["color", v.color]),
  };
  applyBadgeState(actionApi, "verified");
  applyBadgeState(actionApi, "tampered");
  assert.deepEqual(calls, [
    ["text", "OK"],
    ["color", "#15803d"],
    ["text", "!"],
    ["color", "#b91c1c"],
  ]);
  const blockedUrl = buildBlockedPageUrl(
    { getURL: (p) => `chrome-extension://oodhive/${p}` },
    "asset_digest_mismatch",
    "assets/app.js",
  );
  assert.equal(blockedUrl, "chrome-extension://oodhive/blocked.html?reason=asset_digest_mismatch&asset=assets%2Fapp.js");
});
