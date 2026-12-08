import { useCallback, useEffect, useRef, useState } from "react";
import {
  BrowserSignInError, browserAccount, browserPatchProfile, sessionHintKey,
  type BrowserProfilePatch, type VerifiedBrowserAccount,
} from "./browserClient";
import { useActivityRenewal } from "./useActivityRenewal";

type AccountRead =
  | { kind: "pending" | "unavailable" | "signed-out"; account?: never }
  | { kind: "verified"; account: VerifiedBrowserAccount };

export type ProfileSaveState =
  | { kind: "idle" | "pending" | "saved" }
  | { kind: "failed"; error: "username_taken" | "invalid_username" | "invalid_avatar_url" | "validation" | "forbidden" | "unavailable" };

function profileError(error: unknown): Extract<ProfileSaveState, { kind: "failed" }>["error"] {
  if (error instanceof BrowserSignInError) {
    if (error.code === "username_taken" || error.code === "invalid_username" || error.code === "invalid_avatar_url") return error.code;
    if (error.code === "invalid_request" || error.code === "validation_error" || error.code === "validation_failed") return "validation";
    if (error.code === "profile_forbidden") return "forbidden";
  }
  return "unavailable";
}

/** Route-scoped proof-bound identity; hints never authorize profile rendering. */
export function useBrowserAccount() {
  const [state, setState] = useState<AccountRead>({ kind: "pending" });
  const [saveState, setSaveState] = useState<ProfileSaveState>({ kind: "idle" });
  const reading = useRef<AbortController | null>(null);
  const writing = useRef<AbortController | null>(null);
  const snapshot = useRef<VerifiedBrowserAccount | null>(null);

  const restore = useCallback(() => {
    reading.current?.abort();
    writing.current?.abort();
    writing.current = null;
    snapshot.current = null;
    const request = new AbortController();
    reading.current = request;
    void browserAccount(request.signal).then(account => {
      if (reading.current === request) {
        snapshot.current = account;
        setState({ kind: "verified", account });
      }
    }).catch((error: unknown) => {
      if (reading.current !== request) return;
      setState({
        kind: error instanceof BrowserSignInError && error.code === "session_unavailable"
          ? "signed-out" : "unavailable",
      });
    }).finally(() => {
      if (reading.current === request) reading.current = null;
    });
  }, []);

  const retry = useCallback(() => {
    setState({ kind: "pending" });
    setSaveState({ kind: "idle" });
    restore();
  }, [restore]);

  const forgetVerifiedAccount = useCallback((keyId: string) => {
    if (snapshot.current?.bindingKeyId !== keyId) return;
    snapshot.current = null;
    reading.current?.abort();
    reading.current = null;
    writing.current?.abort();
    writing.current = null;
    setState({ kind: "signed-out" });
    setSaveState({ kind: "idle" });
  }, []);
  useActivityRenewal(state.account?.bindingKeyId, writing, forgetVerifiedAccount);

  const resetSave = useCallback(() => {
    if (!writing.current) setSaveState({ kind: "idle" });
  }, []);

  const saveProfile = useCallback(async (changes: BrowserProfilePatch): Promise<boolean> => {
    const account = snapshot.current;
    if (!account || writing.current) return false;
    const request = new AbortController();
    writing.current = request;
    setSaveState({ kind: "pending" });
    try {
      const updated = await browserPatchProfile(account, changes, request.signal);
      if (writing.current !== request || request.signal.aborted || snapshot.current !== account) return false;
      snapshot.current = updated;
      setState({ kind: "verified", account: updated });
      setSaveState({ kind: "saved" });
      return true;
    } catch (error) {
      if (writing.current !== request || request.signal.aborted || snapshot.current !== account) return false;
      if (error instanceof BrowserSignInError
        && (error.code === "session_unavailable" || error.code === "session_changed")) {
        forgetVerifiedAccount(account.bindingKeyId);
      } else {
        setSaveState({ kind: "failed", error: profileError(error) });
      }
      return false;
    } finally {
      if (writing.current === request) writing.current = null;
    }
  }, [forgetVerifiedAccount]);

  useEffect(() => {
    function onStorage(event: StorageEvent) {
      if (event.storageArea !== window.localStorage
        || (event.key !== sessionHintKey && event.key !== null)
        || (event.key === sessionHintKey && event.oldValue === event.newValue)) return;
      retry();
    }
    restore();
    window.addEventListener("storage", onStorage);
    return () => {
      window.removeEventListener("storage", onStorage);
      reading.current?.abort();
      reading.current = null;
      writing.current?.abort();
      writing.current = null;
      snapshot.current = null;
    };
  }, [restore, retry]);

  return { state, retry, saveState, saveProfile, resetSave };
}
