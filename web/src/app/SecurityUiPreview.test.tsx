// @vitest-environment happy-dom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { describe, expect, it } from "vitest";
import { SecurityUiPreview } from "./SecurityUiPreview";

Reflect.set(globalThis, "IS_REACT_ACT_ENVIRONMENT", true);

async function flush(action: () => void) {
  await act(async () => {
    action();
    await Promise.resolve();
  });
}

describe("SecurityUiPreview", () => {
  it("renders all three approved appearances and exercises interactive controls", async () => {
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root: Root = createRoot(container);

    await flush(() => {
      root.render(<SecurityUiPreview />);
    });

    for (const name of ["Carnet commun", "Forge ouverte", "Agora"]) {
      expect(container.textContent).toContain(name);
    }

    const firstPanel = container.querySelector('[data-appearance="carnet"]');
    expect(firstPanel).not.toBeNull();
    if (!(firstPanel instanceof HTMLElement)) return;

    // Switch attestation tier to Desktop and verify degraded banner disappears.
    const desktopBtn = Array.from(firstPanel.querySelectorAll("button")).find(
      b => b.textContent.trim() === "Desktop",
    );
    await flush(() => { desktopBtn?.click(); });
    expect(firstPanel.querySelector('[data-testid="client-integrity-degraded-banner"]')).toBeNull();

    // Switch back to Standard and toggle strict policy off and back on.
    const standardBtn = Array.from(firstPanel.querySelectorAll("button")).find(
      b => b.textContent.trim() === "Standard",
    );
    await flush(() => { standardBtn?.click(); });
    expect(firstPanel.querySelector('[data-testid="client-integrity-degraded-banner"]')).not.toBeNull();

    const checkbox = firstPanel.querySelector("input[type='checkbox']");
    expect(checkbox).toBeInstanceOf(HTMLInputElement);
    if (checkbox instanceof HTMLInputElement) {
      await flush(() => { checkbox.click(); });
      expect(firstPanel.textContent).toContain("Politique standard rétablie");
      await flush(() => { checkbox.click(); });
      expect(firstPanel.textContent).toContain("Politique stricte activée");
    }

    // Exercise invitation form submission and switch-account action.
    const form = firstPanel.querySelector("form");
    expect(form).toBeInstanceOf(HTMLFormElement);
    if (form instanceof HTMLFormElement) {
      await flush(() => { form.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })); });
      expect(firstPanel.textContent).toContain("Lien de vérification simulé envoyé");
    }
    const switchBtn = Array.from(firstPanel.querySelectorAll("button")).find(
      b => b.textContent.includes("Changer de compte"),
    );
    await flush(() => { switchBtn?.click(); });
    expect(firstPanel.textContent).toContain("Redirection vers changement de compte");

    // Open Step-Up modal and complete Passkey path.
    const openModalBtn = Array.from(firstPanel.querySelectorAll("button")).find(
      b => b.textContent.includes("Tester la modale Step-Up"),
    );
    await flush(() => { openModalBtn?.click(); });
    const passkeyVerifyBtn = Array.from(document.body.querySelectorAll("button")).find(
      b => b.textContent.includes("Vérifier avec une clé d’accès"),
    );
    await flush(() => { passkeyVerifyBtn?.click(); });
    expect(firstPanel.textContent).toContain("Clé d’accès vérifiée");

    // Re-open Step-Up modal and complete TOTP path.
    await flush(() => { openModalBtn?.click(); });
    const totpTab = Array.from(document.body.querySelectorAll("button")).find(
      b => b.textContent.includes("Code d’authentification"),
    );
    await flush(() => { totpTab?.click(); });
    const totpInput = document.body.querySelector("input[name='totp_code']");
    const modalForm = document.body.querySelector("div[role='dialog'] form");
    if (totpInput instanceof HTMLInputElement && modalForm instanceof HTMLFormElement) {
      const desc = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value");
      const setter: unknown = desc ? Reflect.get(desc, "set") : undefined;
      if (typeof setter === "function") Reflect.apply(setter, totpInput, ["123456"]);
      await flush(() => { totpInput.dispatchEvent(new Event("input", { bubbles: true })); });
      await flush(() => { modalForm.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })); });
      expect(firstPanel.textContent).toContain("Code TOTP 123456 accepté");
    }

    // Re-open Step-Up modal and cancel.
    await flush(() => { openModalBtn?.click(); });
    const cancelBtn = Array.from(document.body.querySelectorAll("button")).find(
      b => b.textContent.trim() === "Annuler",
    );
    await flush(() => { cancelBtn?.click(); });

    await flush(() => { root.unmount(); });
    container.remove();
  });
});
