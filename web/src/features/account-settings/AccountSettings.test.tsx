// @vitest-environment happy-dom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { MemoryRouter } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";
import { AccountSettingsView } from "./AccountSettingsView";
import { PasswordChangeSettings } from "./PasswordChangeSettings";
import { ProfileEditor, type ProfileChanges } from "./ProfileEditor";

Reflect.set(globalThis, "IS_REACT_ACT_ENVIRONMENT", true);

async function flush(action: () => void) {
  await act(async () => {
    action();
    await Promise.resolve();
  });
}

function getInput(container: HTMLElement, name: string): HTMLInputElement {
  const el = container.querySelector(`input[name="${name}"]`);
  if (!(el instanceof HTMLInputElement)) throw new Error(`Missing input: ${name}`);
  return el;
}

function getForm(container: HTMLElement): HTMLFormElement {
  const el = container.querySelector("form");
  if (!(el instanceof HTMLFormElement)) throw new Error("Missing form");
  return el;
}

function setInputValue(input: HTMLInputElement, value: string) {
  const desc = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value");
  const setter: unknown = desc ? Reflect.get(desc, "set") : undefined;
  if (typeof setter === "function") Reflect.apply(setter, input, [value]);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

function findButton(container: HTMLElement, text: string): HTMLButtonElement {
  const button = Array.from(container.querySelectorAll("button")).find(b => b.textContent.trim() === text);
  if (!button) throw new Error(`Button not found: ${text}`);
  return button;
}

afterEach(() => {
  vi.restoreAllMocks();
});

describe("AccountSettingsView", () => {
  it("renders pending, unavailable, signed-out, and verified states with safe avatar filtering", async () => {
    const onRetry = vi.fn();
    const onSave = vi.fn(() => Promise.resolve(true));
    const onResetSave = vi.fn();
    const onSignOut = vi.fn();
    const baseProps = {
      onRetry, saving: false, saved: false, saveError: undefined,
      onSave, onResetSave, logoutState: "idle" as const, onSignOut,
    };

    const container = document.createElement("div");
    document.body.appendChild(container);
    let root: Root | null = null;
    try {
      await flush(() => {
        root = createRoot(container);
        root.render(<MemoryRouter><AccountSettingsView {...baseProps} state={{ kind: "pending" }} /></MemoryRouter>);
      });
      expect(container.textContent).toContain("Chargement du compte");

      await flush(() => {
        root?.render(<MemoryRouter><AccountSettingsView {...baseProps} state={{ kind: "unavailable" }} /></MemoryRouter>);
      });
      await flush(() => { findButton(container, "Réessayer").click(); });
      expect(onRetry).toHaveBeenCalledTimes(1);

      await flush(() => {
        root?.render(<MemoryRouter><AccountSettingsView {...baseProps} state={{ kind: "signed-out" }} /></MemoryRouter>);
      });
      expect(container.textContent).toContain("Connecte-toi pour consulter ton compte");

      for (const badAvatar of ["http://insecure.example/a.png", "https://user:pass@example.test/a.png", "https://example.test/a.png#frag", "not-a-url"]) {
        await flush(() => {
          root?.render(
            <MemoryRouter>
              <AccountSettingsView
                {...baseProps}
                state={{ kind: "verified", account: { username: "alice", email: null, avatar_url: badAvatar } }}
              />
            </MemoryRouter>,
          );
        });
        expect(container.querySelector("img")).toBeNull();
        expect(container.textContent).toContain("Aucun avatar");
        expect(container.textContent).toContain("Aucune adresse e-mail");
      }

      await flush(() => {
        root?.render(
          <MemoryRouter>
            <AccountSettingsView
              {...baseProps}
              saved
              logoutState="failed"
              notice={<div>Notice</div>}
              signInMethods={<div>Methods</div>}
              state={{ kind: "verified", account: { username: "alice", email: "alice@example.test", avatar_url: "https://cdn.example.test/a.png" } }}
            />
          </MemoryRouter>,
        );
      });
      expect(container.querySelector("img")?.getAttribute("src")).toBe("https://cdn.example.test/a.png");
      expect(container.textContent).toContain("Impossible de confirmer ta déconnexion");
      expect(container.textContent).toContain("Le profil a été enregistré");
      expect(container.textContent).toContain("Methods");

      await flush(() => { findButton(container, "Se déconnecter").click(); });
      expect(onSignOut).toHaveBeenCalledTimes(1);

      await flush(() => { findButton(container, "Modifier le profil").click(); });
      expect(onResetSave).toHaveBeenCalledTimes(1);
      expect(container.querySelector('input[name="username"]')).not.toBeNull();

      await flush(() => { findButton(container, "Annuler").click(); });
      expect(onResetSave).toHaveBeenCalledTimes(2);
      expect(container.querySelector('input[name="username"]')).toBeNull();

      await flush(() => {
        root?.render(
          <MemoryRouter>
            <AccountSettingsView
              {...baseProps}
              logoutState="pending"
              state={{ kind: "verified", account: { username: "alice", email: "alice@example.test", avatar_url: null } }}
            />
          </MemoryRouter>,
        );
      });
      expect(container.textContent).toContain("Déconnexion en cours");
    } finally {
      await flush(() => { root?.unmount(); });
      container.remove();
    }
  });
});

describe("ProfileEditor", () => {
  it("submits only changed fields, clears empty avatar to null, and renders all error states", async () => {
    const saved: ProfileChanges[] = [];
    const onSave = vi.fn((changes: ProfileChanges) => { saved.push(changes); return Promise.resolve(true); });
    const onSaved = vi.fn();
    const onCancel = vi.fn();
    const container = document.createElement("div");
    document.body.appendChild(container);
    let root: Root | null = null;
    try {
      await flush(() => {
        root = createRoot(container);
        root.render(
          <ProfileEditor
            saved={{ username: "alice", avatar_url: "https://cdn.example.test/old.png" }}
            saving={false}
            error={undefined}
            onSave={onSave}
            onCancel={onCancel}
            onSaved={onSaved}
          />,
        );
      });
      await flush(() => {
        setInputValue(getInput(container, "username"), "alice_new");
        setInputValue(getInput(container, "avatar_url"), "");
      });
      await flush(() => {
        getForm(container).dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
      });
      expect(saved).toEqual([{ username: "alice_new", avatar_url: null }]);
      expect(onSaved).toHaveBeenCalledTimes(1);

      for (const [code, fragment] of [
        ["username_taken", "déjà utilisé"],
        ["invalid_username", "3 à 50 caractères"],
        ["invalid_avatar_url", "URL HTTPS valide"],
        ["validation", "Vérifiez le nom"],
        ["forbidden", "n’est pas autorisée"],
        ["unavailable", "n’a pas pu être confirmé"],
      ] as const) {
        await flush(() => {
          root?.render(
            <ProfileEditor
              saved={{ username: "alice", avatar_url: null }}
              saving={code === "unavailable"}
              error={code}
              onSave={onSave}
              onCancel={onCancel}
              onSaved={onSaved}
            />,
          );
        });
        expect(container.textContent).toContain(fragment);
      }
      expect(container.textContent).toContain("Enregistrement en cours");
    } finally {
      await flush(() => { root?.unmount(); });
      container.remove();
    }
  });
});

describe("PasswordChangeSettings", () => {
  it("handles open, field-specific errors, clearing, success, and cancel", async () => {
    const onChangePassword = vi.fn()
      .mockRejectedValueOnce(new Error("wrong_current"))
      .mockRejectedValueOnce(new Error("weak_next"))
      .mockResolvedValueOnce(undefined);
    const showError = (err: unknown): { message: string; field?: "current" | "next" } => {
      if (err instanceof Error && err.message === "wrong_current") return { message: "Mot de passe actuel invalide", field: "current" };
      if (err instanceof Error && err.message === "weak_next") return { message: "Mot de passe faible", field: "next" };
      return { message: "Indisponible" };
    };

    const container = document.createElement("div");
    document.body.appendChild(container);
    let root: Root | null = null;
    try {
      await flush(() => {
        root = createRoot(container);
        root.render(<PasswordChangeSettings onChangePassword={onChangePassword} showError={showError} />);
      });
      await flush(() => { findButton(container, "Changer le mot de passe").click(); });

      await flush(() => {
        setInputValue(getInput(container, "current-password"), "OldPass1!");
        setInputValue(getInput(container, "new-password"), "NewPass123!");
      });
      await flush(() => { getForm(container).dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })); });
      expect(container.textContent).toContain("Mot de passe actuel invalide");
      expect(getInput(container, "current-password").value).toBe("");
      expect(getInput(container, "new-password").value).toBe("NewPass123!");

      await flush(() => { setInputValue(getInput(container, "current-password"), "CorrectOld1!"); });
      await flush(() => { getForm(container).dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })); });
      expect(container.textContent).toContain("Mot de passe faible");
      expect(getInput(container, "current-password").value).toBe("CorrectOld1!");
      expect(getInput(container, "new-password").value).toBe("");

      await flush(() => { setInputValue(getInput(container, "new-password"), "StrongNew123!"); });
      await flush(() => { getForm(container).dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })); });
      expect(container.textContent).toContain("Le mot de passe a été modifié");

      await flush(() => { findButton(container, "Changer le mot de passe").click(); });
      await flush(() => { findButton(container, "Annuler").click(); });
      expect(container.querySelector("form")).toBeNull();
    } finally {
      await flush(() => { root?.unmount(); });
      container.remove();
    }
  });

  it("preserves password inputs on step-up cancel and ignores duplicate submits or aborted completions", async () => {
    let resolveInFlight: (() => void) | undefined;
    let rejectInFlight: ((error: Error) => void) | undefined;
    const onChangePassword = vi.fn()
      .mockRejectedValueOnce(new Error("step_up_cancelled"))
      .mockImplementationOnce(() => new Promise<void>((resolve) => { resolveInFlight = resolve; }))
      .mockImplementationOnce(() => new Promise<void>((_resolve, reject) => { rejectInFlight = reject; }));
    const showError = (err: unknown): { message: string; field?: "current" | "next"; preserveInputs?: boolean } => {
      if (err instanceof Error && err.message === "step_up_cancelled") {
        return { message: "Vérification annulée. Tes champs ont été conservés.", preserveInputs: true };
      }
      return { message: "Indisponible" };
    };

    const container = document.createElement("div");
    document.body.appendChild(container);
    let root: Root | null = null;
    const unmount = async () => {
      const current = root;
      root = null;
      if (current) await flush(() => { current.unmount(); });
    };
    try {
      await flush(() => {
        root = createRoot(container);
        root.render(<PasswordChangeSettings onChangePassword={onChangePassword} showError={showError} />);
      });
      await flush(() => { findButton(container, "Changer le mot de passe").click(); });
      await flush(() => {
        setInputValue(getInput(container, "current-password"), "OldPass1!");
        setInputValue(getInput(container, "new-password"), "NewPass123!");
      });
      await flush(() => { getForm(container).dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })); });
      expect(container.textContent).toContain("Vérification annulée");
      expect(getInput(container, "current-password").value).toBe("OldPass1!");
      expect(getInput(container, "new-password").value).toBe("NewPass123!");

      // Double submit while pending is ignored; unmounting aborts and ignores late resolution.
      await flush(() => { getForm(container).dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })); });
      await flush(() => { getForm(container).dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })); });
      expect(onChangePassword).toHaveBeenCalledTimes(2);
      await unmount();
      await flush(() => { resolveInFlight?.(); });

      // Unmounting while a second submission rejects also ignores late error handling.
      await flush(() => {
        root = createRoot(container);
        root.render(<PasswordChangeSettings onChangePassword={onChangePassword} showError={showError} />);
      });
      await flush(() => { findButton(container, "Changer le mot de passe").click(); });
      await flush(() => { getForm(container).dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })); });
      await unmount();
      await flush(() => { rejectInFlight?.(new Error("late_failure")); });
    } finally {
      await unmount();
      container.remove();
    }
  });
});
