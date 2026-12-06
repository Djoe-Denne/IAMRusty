import { useEffect, type RefObject } from "react";
import { BrowserSignInError, browserRenew } from "./browserClient";

const renewalInterval = 10 * 60_000;
const failedAttemptDelay = 30_000;
let schedule: { keyId: string; nextAttempt: number } | undefined;

/** Activity may request renewal; reading, waiting and restoring a tab never do. */
export function useActivityRenewal(
  keyId: string | undefined,
  ending: RefObject<AbortController | null>,
  onSessionUnavailable: (keyId: string) => void,
) {
  useEffect(() => {
    if (!keyId) return;
    const bindingKeyId = keyId;
    let active: AbortController | null = null;
    function onActivity(event: Event) {
      if (!event.isTrusted || document.visibilityState !== "visible" || active || ending.current) return;
      // Activation keys produce a click; wait so the logout handler can run first.
      if (event instanceof KeyboardEvent && (event.repeat || event.key === "Enter" || event.key === " ")) return;
      const now = performance.now();
      if (schedule?.keyId === bindingKeyId && now < schedule.nextAttempt) return;
      schedule = { keyId: bindingKeyId, nextAttempt: now + failedAttemptDelay };

      const request = new AbortController();
      active = request;
      void browserRenew(bindingKeyId, request.signal).then(() => {
        if (active === request) {
          schedule = { keyId: bindingKeyId, nextAttempt: performance.now() + renewalInterval };
        }
      }).catch((error: unknown) => {
        if (active === request && !ending.current && error instanceof BrowserSignInError
          && (error.code === "session_unavailable" || error.code === "session_changed")) {
          onSessionUnavailable(bindingKeyId);
        }
      }).finally(() => {
        if (active === request) active = null;
      });
    }
    window.addEventListener("click", onActivity);
    window.addEventListener("keydown", onActivity);
    return () => {
      window.removeEventListener("click", onActivity);
      window.removeEventListener("keydown", onActivity);
      active?.abort();
      active = null;
    };
  }, [ending, keyId, onSessionUnavailable]);
}
