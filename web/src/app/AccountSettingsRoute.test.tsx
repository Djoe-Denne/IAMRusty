// @vitest-environment happy-dom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { MemoryRouter } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";
import { UiAppearanceProvider } from "../shared/ui/UiAppearanceProvider";
import { AccountSettingsRoute } from "./AccountSettingsRoute";

Reflect.set(globalThis, "IS_REACT_ACT_ENVIRONMENT", true);

const mocks = vi.hoisted(() => ({
  navigate: vi.fn(),
  useBrowserAccount: vi.fn(),
  useAddressLink: vi.fn(),
  changePassword: vi.fn(),
}));

vi.mock("react-router", async (importOriginal) => ({
  ...await importOriginal<typeof import("react-router")>(),
  useNavigate: () => mocks.navigate,
}));
vi.mock("../features/sign-in/useBrowserAccount", () => ({
  useBrowserAccount: mocks.useBrowserAccount,
}));
vi.mock("../features/sign-in/ProfileAddresses", () => ({
  AddressConfirmation: ({ onVerified, onDismiss }: { onVerified: () => void; onDismiss: () => void }) => (
    <div>
      <button type="button" onClick={onVerified}>mock-verify-address</button>
      <button type="button" onClick={onDismiss}>mock-dismiss-address</button>
    </div>
  ),
  ProfileAddresses: () => <div>mock-profile-addresses</div>,
  useAddressLink: mocks.useAddressLink,
}));
vi.mock("../features/sign-in/GithubLinkSettings", () => ({
  GithubLinkSettings: () => <div>mock-github-link</div>,
}));
vi.mock("../features/sign-in/WorkLinkSettings", () => ({
  WorkLinkSettings: ({ onLinked }: { onLinked: () => void }) => (
    <button type="button" onClick={onLinked}>mock-work-linked</button>
  ),
}));
vi.mock("../features/sign-in/TotpSettings", () => ({
  TotpSettings: () => <div>mock-totp</div>,
}));
vi.mock("../features/sign-in/ProtectionNotice", () => ({
  ProtectionNotice: () => <div>mock-protection-notice</div>,
}));
vi.mock("../features/account-lifecycle/AccountLifecyclePanel", () => ({
  AccountLifecyclePanel: () => <div>mock-account-lifecycle</div>,
}));
vi.mock("../features/sign-in/browserClient", async (importOriginal) => ({
  ...await importOriginal<typeof import("../features/sign-in/browserClient")>(),
  browserChangePassword: mocks.changePassword,
}));

afterEach(() => {
  vi.resetAllMocks();
});

async function flush(action: () => void) {
  await act(async () => {
    action();
    await Promise.resolve();
  });
}

describe("AccountSettingsRoute", () => {
  it("wires verified account actions, password change, address/work callbacks, and sign-out navigation", async () => {
    const signOut = vi.fn().mockResolvedValueOnce(true).mockResolvedValueOnce(false);
    const dismiss = vi.fn();
    mocks.useAddressLink.mockReturnValue({ link: { revision: 1, token: "tok" }, dismiss });
    mocks.changePassword.mockResolvedValue(undefined);
    mocks.useBrowserAccount.mockReturnValue({
      state: {
        kind: "verified",
        account: {
          id: "11111111-2222-4333-8444-555555555555",
          username: "alice",
          email: "alice@example.invalid",
          avatar_url: null,
          github_linked: true,
          bindingKeyId: "k".repeat(43),
        },
      },
      retry: vi.fn(),
      saveState: { kind: "failed", error: "validation" },
      saveProfile: vi.fn(() => Promise.resolve(true)),
      resetSave: vi.fn(),
      logoutState: "idle",
      signOut,
    });

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root: Root = createRoot(container);
    try {
      await flush(() => {
        root.render(
          <MemoryRouter>
            <UiAppearanceProvider>
              <AccountSettingsRoute />
            </UiAppearanceProvider>
          </MemoryRouter>,
        );
      });
      expect(container.textContent).toContain("mock-protection-notice");
      expect(container.textContent).toContain("mock-profile-addresses");
      expect(container.textContent).toContain("mock-account-lifecycle");

      const findBtn = (label: string) =>
        Array.from(container.querySelectorAll("button")).find((b) => b.textContent.trim() === label);
      await flush(() => { findBtn("mock-verify-address")?.click(); });
      await flush(() => { findBtn("mock-work-linked")?.click(); });
      await flush(() => { findBtn("mock-dismiss-address")?.click(); });
      expect(dismiss).toHaveBeenCalledTimes(1);

      await flush(() => { findBtn("Se déconnecter")?.click(); });
      expect(mocks.navigate).toHaveBeenCalledWith("/", { replace: true, state: "confirmed-settings-logout" });

      // Signed-out branch omits sign-in methods cleanly.
      mocks.useBrowserAccount.mockReturnValue({
        state: { kind: "signed-out" },
        retry: vi.fn(),
        saveState: { kind: "idle" },
        saveProfile: vi.fn(() => Promise.resolve(false)),
        resetSave: vi.fn(),
        logoutState: "idle",
        signOut,
      });
      await flush(() => {
        root.render(
          <MemoryRouter>
            <UiAppearanceProvider>
              <AccountSettingsRoute />
            </UiAppearanceProvider>
          </MemoryRouter>,
        );
      });
      expect(container.textContent).not.toContain("mock-profile-addresses");
    } finally {
      await flush(() => { root.unmount(); });
      container.remove();
    }
  });
});
