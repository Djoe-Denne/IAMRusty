/**
 * Manifest V3 service worker updating the quiet green toolbar badge on verified
 * loads and redirecting immediately to the extension-owned tamper block page
 * if any byte mismatches the pinned offline signature + Rekor proof.
 */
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
