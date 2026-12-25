// @vitest-environment happy-dom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { MemoryRouter } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";
import { UiAppearanceProvider } from "../../shared/ui/UiAppearanceProvider";
import { LostApp, ReplaceApp } from "./AuthenticatorChange";
import * as browserClient from "./browserClient";
import { AddressConfirmation, ProfileAddresses, useAddressLink } from "./ProfileAddresses";
import { TotpSettings } from "./TotpSettings";

Reflect.set(globalThis, "IS_REACT_ACT_ENVIRONMENT", true);

async function flush(action: () => void) {
  await act(async () => {
    action();
    await Promise.resolve();
  });
}

const KEY_1 = "K".repeat(43);
const KEY_2 = "N".repeat(43);
const OWNER_ID = "11111111-2222-4333-8444-555555555555";
const REQ_ID = "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee";
const TOKEN = "T".repeat(43);
const ENROLLMENT: browserClient.BrowserTotpEnrollment = {
  id: "99999999-8888-4777-8666-555555555555",
  uri: "otpauth://totp/oodhive:alice?secret=JBSWY3DPEHPK3PXP&issuer=oodhive",
  issuer: "oodhive",
  key: "JBSWY3DPEHPK3PXP",
};

function getInput(container: HTMLElement, name: string): HTMLInputElement {
  const el = container.querySelector(`input[name="${name}"]`);
  if (!(el instanceof HTMLInputElement)) throw new Error(`Missing input: ${name}`);
  return el;
}

function setInputValue(input: HTMLInputElement, value: string) {
  const desc = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value");
  const setter: unknown = desc ? Reflect.get(desc, "set") : undefined;
  if (typeof setter === "function") Reflect.apply(setter, input, [value]);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

function clickButton(container: HTMLElement, text: string) {
  const button = Array.from(container.querySelectorAll("button")).find(b => b.textContent.trim() === text);
  if (!button) throw new Error(`Button not found: ${text}`);
  button.click();
}

afterEach(() => {
  window.sessionStorage.clear();
  vi.restoreAllMocks();
});

describe("TotpSettings and AuthenticatorChange", () => {
  it("handles status failure/retry, enrollment begin, validation errors, confirm, and cancel", async () => {
    vi.spyOn(browserClient, "browserTotpStatus")
      .mockRejectedValueOnce(new Error("down"))
      .mockResolvedValueOnce({ enabled: false, enrollmentAvailable: true })
      .mockResolvedValue({ enabled: false, enrollmentAvailable: true });
    vi.spyOn(browserClient, "browserBeginTotp")
      .mockResolvedValueOnce(ENROLLMENT)
      .mockResolvedValueOnce(ENROLLMENT);
    vi.spyOn(browserClient, "browserConfirmTotp")
      .mockRejectedValueOnce(new browserClient.BrowserSignInError("invalid_totp_confirmation"))
      .mockRejectedValueOnce(new browserClient.BrowserSignInError("totp_throttled"))
      .mockResolvedValueOnce("REC-1234-ABCD");
    const cancelSpy = vi.spyOn(browserClient, "browserCancelTotp").mockResolvedValueOnce(undefined);

    const container = document.createElement("div");
    document.body.appendChild(container);
    let root: Root | null = null;
    try {
      await flush(() => {
        root = createRoot(container);
        root.render(
          <MemoryRouter initialEntries={["/account/settings#double-authentification"]}>
            <TotpSettings bindingKeyId={KEY_1} username="alice" owner={OWNER_ID} />
          </MemoryRouter>,
        );
      });
      expect(container.textContent).toContain("n’a pas pu être vérifié");

      await flush(() => { clickButton(container, "Réessayer"); });
      expect(container.textContent).toContain("Activer la double authentification");

      await flush(() => { clickButton(container, "Activer la double authentification"); });
      expect(container.textContent).toContain("JBSWY3DPEHPK3PXP");
      await flush(() => { clickButton(container, "Annuler"); });
      expect(cancelSpy).toHaveBeenCalledTimes(1);

      await flush(() => { clickButton(container, "Activer la double authentification"); });
      const submitTotp = () => {
        setInputValue(getInput(container, "current-password"), "Password123!");
        setInputValue(getInput(container, "totp-code"), "123456");
        container.querySelector("form")?.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
      };
      await flush(submitTotp);
      expect(container.textContent).toContain("Le mot de passe ou le code est incorrect");

      await flush(submitTotp);
      expect(container.textContent).toContain("Trop de tentatives");

      await flush(submitTotp);
      expect(container.textContent).toContain("REC-1234-ABCD");
      await flush(() => { clickButton(container, "J’ai enregistré mon code"); });
      expect(container.textContent).toContain("Changer d’application");
    } finally {
      await flush(() => { root?.unmount(); });
      container.remove();
    }
  });

  it("exercises ReplaceApp and LostApp prepare, error, confirm, and cancel flows", async () => {
    vi.spyOn(browserClient, "requestReplacement")
      .mockRejectedValueOnce(new Error("down"))
      .mockResolvedValueOnce(REQ_ID);
    vi.spyOn(browserClient, "prepareApp")
      .mockRejectedValueOnce(new browserClient.BrowserSignInError("invalid_code"))
      .mockResolvedValueOnce(ENROLLMENT);
    vi.spyOn(browserClient, "confirmApp").mockResolvedValueOnce("NEW-REC-CODE");
    const onBack = vi.fn();

    const container = document.createElement("div");
    document.body.appendChild(container);
    let root: Root | null = null;
    try {
      await flush(() => {
        root = createRoot(container);
        root.render(<MemoryRouter><ReplaceApp bindingKeyId={KEY_1} owner={OWNER_ID} /></MemoryRouter>);
      });
      await flush(() => { clickButton(container, "Me reconnecter pour changer d’application"); });
      expect(container.textContent).toContain("Impossible de préparer le changement");
      await flush(() => { clickButton(container, "Me reconnecter pour changer d’application"); });
      expect(window.sessionStorage.getItem("oodhive-app-replacement")).toContain(REQ_ID);

      window.sessionStorage.setItem("oodhive-app-replacement", `${OWNER_ID}:${REQ_ID}:${String(Date.now())}:${KEY_1}`);
      await flush(() => {
        root?.render(<MemoryRouter><ReplaceApp key="with-intent" bindingKeyId={KEY_2} owner={OWNER_ID} /></MemoryRouter>);
      });
      expect(container.textContent).toContain("Configurer la nouvelle application");

      await flush(() => {
        root?.render(
          <UiAppearanceProvider>
            <MemoryRouter><LostApp onBack={onBack} source="password" /></MemoryRouter>
          </UiAppearanceProvider>,
        );
      });
      await flush(() => {
        setInputValue(getInput(container, "recovery-code"), "BAD-CODE");
        container.querySelector("form")?.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
      });
      expect(container.textContent).toContain("Code de secours non valide");

      await flush(() => {
        setInputValue(getInput(container, "recovery-code"), "GOOD-CODE");
        container.querySelector("form")?.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
      });
      expect(container.textContent).toContain("Scanne ce QR code");

      await flush(() => {
        setInputValue(getInput(container, "new-app-code"), "654321");
        container.querySelector("form")?.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
      });
      expect(container.textContent).toContain("NEW-REC-CODE");
    } finally {
      await flush(() => { root?.unmount(); });
      container.remove();
    }
  });
});

describe("ProfileAddresses and AddressConfirmation", () => {
  it("loads saved addresses, requests verification links, and handles throttling and confirmation", async () => {
    vi.spyOn(browserClient, "savedAddresses")
      .mockResolvedValueOnce([])
      .mockResolvedValueOnce([
        { id: "addr-1", email: "primary@example.test", isPrimary: true, verified: true },
        { id: "addr-2", email: "secondary@example.test", isPrimary: false, verified: false },
      ]);
    vi.spyOn(browserClient, "requestAddressLink")
      .mockResolvedValueOnce(undefined)
      .mockRejectedValueOnce(new browserClient.BrowserSignInError("too_many_attempts"));
    vi.spyOn(browserClient, "confirmAddressLink")
      .mockRejectedValueOnce(new browserClient.BrowserSignInError("address_unavailable"))
      .mockResolvedValueOnce(undefined);

    const onVerified = vi.fn();
    const onDismiss = vi.fn();
    const account: browserClient.VerifiedBrowserAccount = {
      id: OWNER_ID, username: "alice", email: "primary@example.test", avatar_url: null, bindingKeyId: KEY_1, github_linked: false,
    };

    window.sessionStorage.setItem("oodhive-pending-address", `${String(Date.now())}:${TOKEN}`);
    let hookVal!: ReturnType<typeof useAddressLink>;
    function HookProbe() {
      hookVal = useAddressLink();
      return null;
    }

    const container = document.createElement("div");
    document.body.appendChild(container);
    let root: Root | null = null;
    try {
      await flush(() => {
        root = createRoot(container);
        root.render(
          <MemoryRouter>
            <HookProbe />
            <AddressConfirmation token={TOKEN} account={account} onVerified={onVerified} onDismiss={onDismiss} />
            <ProfileAddresses bindingKeyId={KEY_1} />
          </MemoryRouter>,
        );
      });
      expect(hookVal.link.token).toBeNull();
      expect(window.sessionStorage.getItem("oodhive-pending-address")).toBeNull();

      await flush(() => { clickButton(container, "Confirmer l’adresse"); });
      expect(container.textContent).toContain("ne peut pas être utilisé");

      await flush(() => {
        root?.render(
          <MemoryRouter>
            <AddressConfirmation key="retry" token={TOKEN} account={account} onVerified={onVerified} onDismiss={onDismiss} />
            <ProfileAddresses bindingKeyId={KEY_1} />
          </MemoryRouter>,
        );
      });
      await flush(() => { clickButton(container, "Confirmer l’adresse"); });
      expect(onVerified).toHaveBeenCalledTimes(1);
      expect(container.textContent).toContain("Adresse e-mail vérifiée");

      await flush(() => { clickButton(container, "Afficher mes adresses"); });
      expect(container.textContent).toContain("Aucune adresse enregistrée");

      await flush(() => { clickButton(container, "Actualiser mes adresses"); });
      expect(container.textContent).toContain("secondary@example.test");

      await flush(() => { clickButton(container, "Envoyer un lien de vérification"); });
      expect(container.textContent).toContain("Demande enregistrée");

      await flush(() => { clickButton(container, "Renvoyer le lien"); });
      expect(container.textContent).toContain("Patiente une minute");
    } finally {
      await flush(() => { root?.unmount(); });
      container.remove();
    }
  });
});
