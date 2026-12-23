/**
 * Manifest V3 service worker updating the quiet green toolbar badge on verified
 * loads and redirecting immediately to the extension-owned tamper block page
 * if any byte mismatches the pinned offline signature + Rekor proof.
 */
import { verifyPreExecutionBundle } from "./verifier.mjs";

export function applyBadgeState(actionApi, status) {
  if (!actionApi) return;
  if (status === "verified") {
    actionApi.setBadgeText({ text: "OK" });
    actionApi.setBadgeBackgroundColor({ color: "#15803d" });
  } else {
    actionApi.setBadgeText({ text: "!" });
    actionApi.setBadgeBackgroundColor({ color: "#b91c1c" });
  }
}

export function buildBlockedPageUrl(runtimeApi, reason, assetPath) {
  const base = runtimeApi.getURL("blocked.html");
  const params = new URLSearchParams({ reason, asset: assetPath });
  return `${base}?${params.toString()}`;
}

/**
 * Verify a fetched response for a tab and redirect the tab immediately to the
 * extension-owned tamper block page on any mismatch or missing proof.
 */
export async function handleVerifiedAssetLoad({
  chromeApi,
  tabId,
  envelope,
  pinnedPublicKey,
  pinnedRekorPublicKey,
  minSequence = 1,
  assetPath,
  assetBytes,
}) {
  const outcome = await verifyPreExecutionBundle({
    envelope,
    pinnedPublicKey,
    pinnedRekorPublicKey,
    minSequence,
    assetPath,
    assetBytes,
  });
  applyBadgeState(chromeApi?.action, outcome.status);
  if (outcome.status !== "verified" && typeof tabId === "number" && tabId >= 0 && chromeApi?.tabs?.update) {
    const blockedUrl = buildBlockedPageUrl(chromeApi.runtime, outcome.reason, String(assetPath ?? ""));
    await chromeApi.tabs.update(tabId, { url: blockedUrl });
  }
  return outcome;
}

/**
 * Register MV3 webRequest observation listeners on oodhive origins.
 * In Chromium MV3 without enterprise blocking policy, this audits completed
 * main_frame/script loads and redirects compromised tabs cold to `blocked.html`.
 */
export function registerVerifierListeners(chromeApi, loadVerificationInputs) {
  const onCompleted = chromeApi?.webRequest?.onCompleted;
  if (!onCompleted?.addListener || typeof loadVerificationInputs !== "function") {
    return false;
  }
  onCompleted.addListener(
    (details) => {
      if (details.tabId < 0) return;
      void Promise.resolve(loadVerificationInputs(details))
        .then((inputs) => {
          if (!inputs) return null;
          return handleVerifiedAssetLoad({
            chromeApi,
            tabId: details.tabId,
            ...inputs,
          });
        })
        .catch(() => {
          applyBadgeState(chromeApi?.action, "tampered");
        });
    },
    { urls: ["https://*.oodhive.app/*"], types: ["main_frame", "script"] },
  );
  return true;
}

if (typeof globalThis.chrome !== "undefined" && globalThis.chrome?.webRequest?.onCompleted) {
  registerVerifierListeners(globalThis.chrome, async () => null);
}
