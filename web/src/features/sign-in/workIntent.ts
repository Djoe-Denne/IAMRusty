import { useEffect, useState } from "react";
import { browserWorkConnections, normalizeReturnTo, type WorkConnectionChoice } from "./browserClient";
import { BindingUnavailable } from "./browserKey";

// Navigation hints only. IAM must rediscover the choices, check the exact
// signer and enforce the guided restriction. No provider profile is retained.
export type WorkContext = { entry: string; returnTo: string; guided?: boolean };
type Purpose = "signup" | "login" | "pending-link" | "link";
const identifier = /^[A-Za-z0-9_-]{43}$/;

export function workContext(value: unknown): WorkContext | undefined {
  if (!value || typeof value !== "object" || !("entry" in value) || typeof value.entry !== "string"
    || !identifier.test(value.entry) || !("returnTo" in value)) return;
  return { entry: value.entry, returnTo: normalizeReturnTo(value.returnTo), guided: "guided" in value && value.guided === true };
}

export function rememberWork(purpose: Purpose, context: WorkContext, keyId?: string) {
  try {
    window.sessionStorage.setItem(`oodhive-work-${purpose}`, JSON.stringify({
      entry: context.entry, returnTo: context.returnTo, guided: context.guided, keyId, expires: Date.now() + 10 * 60_000,
    }));
  } catch {
    throw new BindingUnavailable();
  }
}

export function readWork(purpose: Purpose) {
  try {
    const raw = window.sessionStorage.getItem(`oodhive-work-${purpose}`);
    if (!raw) return;
    const value: unknown = JSON.parse(raw);
    const context = workContext(value);
    if (!context || !value || typeof value !== "object" || !("expires" in value)
      || typeof value.expires !== "number" || !Number.isSafeInteger(value.expires)) return;
    if (value.expires <= Date.now()) {
      if (purpose !== "link" && window.sessionStorage.getItem(`oodhive-work-${purpose}`) === raw) {
        window.sessionStorage.removeItem(`oodhive-work-${purpose}`);
      }
      return;
    }
    const keyId = "keyId" in value && typeof value.keyId === "string" && identifier.test(value.keyId)
      ? value.keyId : undefined;
    return { ...context, keyId };
  } catch { return; }
}

export function forgetWork(purpose: Purpose, keyId?: string) {
  try {
    if (!keyId || readWork(purpose)?.keyId === keyId) window.sessionStorage.removeItem(`oodhive-work-${purpose}`);
  } catch { /* No client hint grants access or extends the server deadline. */ }
}

export function useWorkChoices(entry: string | undefined) {
  const [discovery, setDiscovery] = useState<{ entry: string; choices: WorkConnectionChoice[] }>();
  useEffect(() => {
    if (!entry) return;
    const request = new AbortController();
    void browserWorkConnections(entry, request.signal).then(choices => {
      if (!request.signal.aborted) setDiscovery({ entry, choices });
    }).catch(() => {
      if (!request.signal.aborted) setDiscovery(undefined);
    });
    return () => { request.abort(); };
  }, [entry]);
  return discovery?.entry === entry ? discovery?.choices : undefined;
}
