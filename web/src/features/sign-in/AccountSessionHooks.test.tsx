// @vitest-environment happy-dom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { MemoryRouter } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";
import { AccountEntry } from "./AccountEntry";
import * as browserClient from "./browserClient";
import { useActivityRenewal } from "./useActivityRenewal";
import { useBrowserAccount } from "./useBrowserAccount";

Reflect.set(globalThis, "IS_REACT_ACT_ENVIRONMENT", true);

async function flush(action: () => void) {
  await act(async () => {
    action();
    await Promise.resolve();
  });
}

const KEY_1 = "K".repeat(43);
const KEY_2 = "M".repeat(43);
const ACCOUNT: browserClient.VerifiedBrowserAccount = {
  id: "11111111-2222-4333-8444-555555555555",
  username: "alice",
  email: "alice@example.test",
  avatar_url: null,
  bindingKeyId: KEY_1,
  github_linked: false,
};

afterEach(() => {
  window.localStorage.clear();
  vi.restoreAllMocks();
});

describe("useActivityRenewal", () => {
  it("renews on trusted click/keydown, skips Enter/Space/repeat, and invokes callback on session_unavailable", async () => {
    const renewSpy = vi.spyOn(browserClient, "browserRenew")
      .mockResolvedValueOnce(undefined)
      .mockRejectedValueOnce(new browserClient.BrowserSignInError("session_unavailable"));
    const onUnavailable = vi.fn();
    let now = 1_000_000;
    vi.spyOn(performance, "now").mockImplementation(() => now);

    function Probe({ keyId }: Readonly<{ keyId: string }>) {
      useActivityRenewal(keyId, { current: null }, onUnavailable);
      return null;
    }

    const container = document.createElement("div");
    const root = createRoot(container);
    try {
      await flush(() => { root.render(<Probe keyId={KEY_1} />); });

      await flush(() => { window.dispatchEvent(new Event("click")); });
      expect(renewSpy).not.toHaveBeenCalled();

      const enterEvent = new KeyboardEvent("keydown", { key: "Enter" });
      Object.defineProperty(enterEvent, "isTrusted", { value: true });
      await flush(() => { window.dispatchEvent(enterEvent); });
      expect(renewSpy).not.toHaveBeenCalled();

      const clickEvent = new Event("click");
      Object.defineProperty(clickEvent, "isTrusted", { value: true });
      await flush(() => { window.dispatchEvent(clickEvent); });
      expect(renewSpy).toHaveBeenCalledTimes(1);

      now += 1000;
      await flush(() => { window.dispatchEvent(clickEvent); });
      expect(renewSpy).toHaveBeenCalledTimes(1);

      now += 11 * 60_000;
      const keyEvent = new KeyboardEvent("keydown", { key: "a" });
      Object.defineProperty(keyEvent, "isTrusted", { value: true });
      await flush(() => { window.dispatchEvent(keyEvent); });
      expect(renewSpy).toHaveBeenCalledTimes(2);
      expect(onUnavailable).toHaveBeenCalledWith(KEY_1);
    } finally {
      await flush(() => { root.unmount(); });
    }
  });
});

describe("AccountEntry", () => {
  it("shows sign-in link without hint, restores verified account with hint, handles logout failure/success and storage sync", async () => {
    const accountSpy = vi.spyOn(browserClient, "browserAccount").mockResolvedValue(ACCOUNT);
    const logoutSpy = vi.spyOn(browserClient, "browserLogout")
      .mockRejectedValueOnce(new browserClient.BrowserSignInError("authentication_unavailable"))
      .mockResolvedValueOnce(undefined);

    const container = document.createElement("div");
    let root: Root | null = null;
    try {
      await flush(() => {
        root = createRoot(container);
        root.render(<MemoryRouter><AccountEntry signInPath="/login" /></MemoryRouter>);
      });
      expect(container.textContent).toContain("Se connecter");
      expect(accountSpy).not.toHaveBeenCalled();

      window.localStorage.setItem(browserClient.sessionHintKey, KEY_1);
      await flush(() => {
        window.dispatchEvent(new StorageEvent("storage", {
          storageArea: window.localStorage,
          key: browserClient.sessionHintKey,
          oldValue: null,
          newValue: KEY_1,
        }));
      });
      expect(container.textContent).toContain("Connecté en tant que alice");

      const findLogoutButton = () => {
        const button = Array.from(container.querySelectorAll("button"))
          .find(b => b.textContent.includes("Se déconnecter"));
        if (!button) throw new Error("Missing logout button");
        return button;
      };
      await flush(() => { findLogoutButton().click(); });
      expect(container.textContent).toContain("Déconnexion non confirmée");

      await flush(() => { findLogoutButton().click(); });
      expect(logoutSpy).toHaveBeenCalledTimes(2);
      expect(container.textContent).toContain("Se connecter");
    } finally {
      await flush(() => { root?.unmount(); });
    }
  });
});

describe("useBrowserAccount", () => {
  it("handles restore, retry, profile save errors/success, signOut, and cross-tab session replacement", async () => {
    const updatedAccount = { ...ACCOUNT, username: "alice_2" };
    vi.spyOn(browserClient, "browserAccount")
      .mockRejectedValueOnce(new browserClient.BrowserSignInError("authentication_unavailable"))
      .mockResolvedValueOnce(ACCOUNT)
      .mockResolvedValueOnce({ ...ACCOUNT, bindingKeyId: KEY_2 });
    vi.spyOn(browserClient, "browserPatchProfile")
      .mockRejectedValueOnce(new browserClient.BrowserSignInError("username_taken"))
      .mockRejectedValueOnce(new browserClient.BrowserSignInError("validation_failed"))
      .mockRejectedValueOnce(new browserClient.BrowserSignInError("profile_forbidden"))
      .mockResolvedValueOnce(updatedAccount)
      .mockRejectedValueOnce(new browserClient.BrowserSignInError("session_unavailable"));
    vi.spyOn(browserClient, "browserLogout")
      .mockRejectedValueOnce(new browserClient.BrowserSignInError("authentication_unavailable"))
      .mockResolvedValueOnce(undefined);

    let api!: ReturnType<typeof useBrowserAccount>;
    function Probe() {
      api = useBrowserAccount();
      return null;
    }

    const container = document.createElement("div");
    const root = createRoot(container);
    try {
      await flush(() => { root.render(<Probe />); });
      expect(api.state.kind).toBe("unavailable");

      await flush(() => { api.retry(); });
      expect(api.state).toEqual({ kind: "verified", account: ACCOUNT });

      await act(async () => { expect(await api.saveProfile({ username: "taken" })).toBe(false); });
      expect(api.saveState).toEqual({ kind: "failed", error: "username_taken" });

      await act(async () => { expect(await api.saveProfile({ username: "bad" })).toBe(false); });
      expect(api.saveState).toEqual({ kind: "failed", error: "validation" });

      await act(async () => { expect(await api.saveProfile({ username: "nope" })).toBe(false); });
      expect(api.saveState).toEqual({ kind: "failed", error: "forbidden" });

      await flush(() => { api.resetSave(); });
      expect(api.saveState).toEqual({ kind: "idle" });

      await act(async () => { expect(await api.saveProfile({ username: "alice_2" })).toBe(true); });
      expect(api.saveState).toEqual({ kind: "saved" });
      expect(api.state).toEqual({ kind: "verified", account: updatedAccount });

      await act(async () => { expect(await api.signOut()).toBe(false); });
      expect(api.logoutState).toBe("failed");

      await act(async () => { expect(await api.signOut()).toBe(true); });
      expect(api.state.kind).toBe("signed-out");

      await flush(() => {
        window.dispatchEvent(new StorageEvent("storage", {
          storageArea: window.localStorage,
          key: browserClient.sessionHintKey,
          oldValue: KEY_1,
          newValue: KEY_2,
        }));
      });
      expect(api.state.kind).toBe("verified");
      await act(async () => { expect(await api.saveProfile({ username: "x" })).toBe(false); });
      expect(api.state.kind).toBe("signed-out");
    } finally {
      await flush(() => { root.unmount(); });
    }
  });
});
