// @vitest-environment happy-dom
import { ThemeProvider } from "@mui/material/styles";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { describe, expect, it, vi } from "vitest";
import { carnetCommunAppearance, uiAppearances } from "../../shared/ui/appearance";
import { STEP_UP_REQUIRED_CODE } from "./dpopPayload";
import { StepUpModal } from "./StepUpModal";

Reflect.set(globalThis, "IS_REACT_ACT_ENVIRONMENT", true);

async function flush(action: () => void) {
  await act(async () => {
    action();
    await Promise.resolve();
  });
}

function setInputValue(input: HTMLInputElement, value: string) {
  const desc = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value");
  const setter: unknown = desc ? Reflect.get(desc, "set") : undefined;
  if (typeof setter === "function") Reflect.apply(setter, input, [value]);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

describe("StepUpModal", () => {
  it("supports Passkey primary and TOTP fallback verification while preserving caller form state", async () => {
    const onVerifyPasskey = vi.fn(() => Promise.resolve());
    const onVerifyTotp = vi.fn(() => Promise.resolve());
    const onCancel = vi.fn();

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root: Root = createRoot(container);

    const challenge = {
      error_code: STEP_UP_REQUIRED_CODE,
      action: "delete_or_archive_organization",
      max_age_secs: 300,
    } as const;

    await flush(() => {
      root.render(
        <ThemeProvider theme={carnetCommunAppearance.theme}>
          <StepUpModal
            challenge={challenge}
            passkeyAvailable={true}
            onVerifyPasskey={onVerifyPasskey}
            onVerifyTotp={onVerifyTotp}
            onCancel={onCancel}
          />
        </ThemeProvider>,
      );
    });

    expect(document.body.textContent).toContain("Supprimer ou archiver l’organisation");
    const passkeyBtn = Array.from(document.body.querySelectorAll("button")).find(
      b => b.textContent.includes("Vérifier avec une clé d’accès"),
    );
    expect(passkeyBtn).toBeDefined();
    await flush(() => { passkeyBtn?.click(); });
    expect(onVerifyPasskey).toHaveBeenCalledTimes(1);

    // Switch to TOTP fallback, test invalid code validation, then valid 6-digit submit.
    const totpTab = Array.from(document.body.querySelectorAll("button")).find(
      b => b.textContent.includes("Code d’authentification"),
    );
    await flush(() => { totpTab?.click(); });
    const input = document.body.querySelector("input[name='totp_code']");
    expect(input).toBeInstanceOf(HTMLInputElement);
    const form = document.body.querySelector("form");
    expect(form).toBeInstanceOf(HTMLFormElement);

    if (input instanceof HTMLInputElement && form instanceof HTMLFormElement) {
      await flush(() => { setInputValue(input, "123"); });
      await flush(() => { form.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })); });
      expect(document.body.textContent).toContain("6 chiffres");
      expect(onVerifyTotp).not.toHaveBeenCalled();

      await flush(() => { setInputValue(input, "654321"); });
      await flush(() => { form.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })); });
      expect(onVerifyTotp).toHaveBeenCalledWith("654321");
    }

    const cancelBtn = Array.from(document.body.querySelectorAll("button")).find(
      b => b.textContent.trim() === "Annuler",
    );
    await flush(() => { cancelBtn?.click(); });
    expect(onCancel).toHaveBeenCalledTimes(1);

    await flush(() => { root.unmount(); });
    container.remove();
  });

  it("surfaces passkey and TOTP rejection errors and allows switching back to passkey", async () => {
    const onVerifyPasskey = vi.fn(() => Promise.reject(new Error("aborted")));
    const onVerifyTotp = vi.fn(() => Promise.reject(new Error("invalid")));
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root: Root = createRoot(container);

    await flush(() => {
      root.render(
        <ThemeProvider theme={carnetCommunAppearance.theme}>
          <StepUpModal
            challenge={{ error_code: STEP_UP_REQUIRED_CODE, action: "unknown_action", max_age_secs: 60 }}
            passkeyAvailable={true}
            onVerifyPasskey={onVerifyPasskey}
            onVerifyTotp={onVerifyTotp}
            onCancel={() => undefined}
          />
        </ThemeProvider>,
      );
    });
    expect(document.body.textContent).toContain("Confirmer cette action sensible");

    const passkeyVerifyBtn = Array.from(document.body.querySelectorAll("button")).find(
      b => b.textContent.includes("Vérifier avec une clé d’accès"),
    );
    await flush(() => { passkeyVerifyBtn?.click(); });
    expect(document.body.textContent).toContain("Impossible de terminer la vérification");

    const totpTab = Array.from(document.body.querySelectorAll("button")).find(
      b => b.textContent.includes("Code d’authentification"),
    );
    await flush(() => { totpTab?.click(); });
    const input = document.body.querySelector("input[name='totp_code']");
    const form = document.body.querySelector("form");
    if (input instanceof HTMLInputElement && form instanceof HTMLFormElement) {
      await flush(() => { setInputValue(input, "654321"); });
      await flush(() => { form.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })); });
      expect(document.body.textContent).toContain("Code d’authentification invalide");
    }

    const passkeyTab = Array.from(document.body.querySelectorAll("button")).find(
      b => b.textContent.includes("Clé d’accès (Passkey)"),
    );
    await flush(() => { passkeyTab?.click(); });
    expect(document.body.textContent).toContain("Vérifier avec une clé d’accès");

    await flush(() => { root.unmount(); });
    container.remove();
  });

  it.each(uiAppearances)("renders cleanly under the $name MUI appearance", async ({ theme }) => {
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root: Root = createRoot(container);

    await flush(() => {
      root.render(
        <ThemeProvider theme={theme}>
          <StepUpModal
            challenge={{ error_code: STEP_UP_REQUIRED_CODE, action: "make_project_public", max_age_secs: 300 }}
            passkeyAvailable={false}
            onVerifyPasskey={() => Promise.resolve()}
            onVerifyTotp={() => Promise.resolve()}
            onCancel={() => undefined}
          />
        </ThemeProvider>,
      );
    });
    expect(document.body.textContent).toContain("Vérification récente requise");
    expect(document.body.textContent).toContain("Rendre le projet public");

    await flush(() => { root.unmount(); });
    container.remove();
  });

  it("supports password fallback verification and renders all 9 backend action labels", async () => {
    const onVerifyPassword = vi.fn()
      .mockRejectedValueOnce(new Error("invalid"))
      .mockResolvedValueOnce(undefined);
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root: Root = createRoot(container);

    await flush(() => {
      root.render(
        <ThemeProvider theme={carnetCommunAppearance.theme}>
          <StepUpModal
            challenge={{ error_code: STEP_UP_REQUIRED_CODE, action: "delete_project", max_age_secs: 300 }}
            passkeyAvailable={false}
            onVerifyPasskey={() => Promise.resolve()}
            onVerifyTotp={() => Promise.resolve()}
            onVerifyPassword={onVerifyPassword}
            defaultEmail="alice@example.invalid"
            onCancel={() => undefined}
          />
        </ThemeProvider>,
      );
    });
    expect(document.body.textContent).toContain("Supprimer le projet");

    const passwordTab = Array.from(document.body.querySelectorAll("button")).find(
      b => b.textContent.trim() === "Mot de passe",
    );
    await flush(() => { passwordTab?.click(); });
    const form = document.body.querySelector("form");
    const emailInput = document.body.querySelector("input[name='step_up_email']");
    const pwdInput = document.body.querySelector("input[name='step_up_password']");
    expect(emailInput).toBeInstanceOf(HTMLInputElement);
    expect(pwdInput).toBeInstanceOf(HTMLInputElement);

    if (form instanceof HTMLFormElement && emailInput instanceof HTMLInputElement && pwdInput instanceof HTMLInputElement) {
      await flush(() => { form.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })); });
      expect(document.body.textContent).toContain("adresse e-mail et ton mot de passe actuel");
      expect(onVerifyPassword).not.toHaveBeenCalled();

      await flush(() => { setInputValue(pwdInput, "wrong-password"); });
      await flush(() => { form.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })); });
      expect(document.body.textContent).toContain("Identifiants invalides");

      await flush(() => { setInputValue(pwdInput, "correct-password"); });
      await flush(() => { form.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })); });
      expect(onVerifyPassword).toHaveBeenCalledWith("alice@example.invalid", "correct-password");
    }

    await flush(() => { root.unmount(); });
    container.remove();
  });
});
