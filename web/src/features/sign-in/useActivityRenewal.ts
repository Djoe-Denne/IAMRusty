import { useEffect, useRef, type RefObject } from "react";
import { browserRenew } from "./browserClient";

const renewalInterval = 10 * 60_000;
const failedAttemptDelay = 30_000;

/** Activity may request renewal; reading, waiting and restoring a tab never do. */
export function useActivityRenewal(
  keyId: string | undefined,
  ending: RefObject<AbortController | null>,
) {
  const schedule = useRef<{ keyId: string; nextAttempt: number } | null>(null);

  useEffect(() => {
    if (!keyId) {
      schedule.current = null;
      return;
    }
    let active: AbortController | null = null;
    function onActivity(event: Event) {
      if (!keyId || !event.isTrusted || document.visibilityState !== "visible" || active || ending.current) return;
      // Activation keys produce a click; wait so the logout handler can run first.
      if (event instanceof KeyboardEvent && (event.repeat || event.key === "Enter" || event.key === " ")) return;
      const now = performance.now();
      const previous = schedule.current;
      if (previous?.keyId === keyId && now < previous.nextAttempt) return;
      schedule.current = { keyId, nextAttempt: now + failedAttemptDelay };

      const request = new AbortController();
      active = request;
      void browserRenew(keyId, request.signal).then(() => {
        if (active === request) {
          schedule.current = { keyId, nextAttempt: performance.now() + renewalInterval };
        }
      }).catch(() => {
        // A transport failure grants no extra idle time or authority. A later
        // user action can use a fresh proof after the short backoff.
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
  }, [ending, keyId]);
}
